//! Feature `image`: a GPT partition of a VHDX, through `vhdkit` and `diskkit`. Both are optional
//! dependencies from crates.io; the default build does not use them.
//!
//! The chain follows `tests/real_volume.rs`: the VHDX is read by position
//! (`vhdkit`), the GPT header is at LBA 1 and the entry array at `PartitionEntryLBA`, and the
//! chosen entry becomes a byte range of the virtual disk. Every LBA counts logical blocks of the
//! size the VHDX states (512 or 4,096 bytes); no other size is tried. If that primary copy does not parse or verify, the backup copy (header in
//! the last logical block, entry array at its `PartitionEntryLBA`) is used, with a warning,
//! but only if LBA 0 holds a protective MBR: a disk reformatted with a legacy MBR can keep a
//! stale backup GPT (UEFI 2.10, 5.3.2, as `diskkit`'s `docs/sources.md` records it).
//!
//! A used entry whose range is bad is skipped with a warning, unless it is the selected one.

use std::path::Path;

use diskkit::gpt::Header;
use ntfskit::{ByteSource, Error};

use crate::Failure;
use crate::source::{PartSel, PosFile, ReadFail};

/// The largest GPT entry array read: 1 MiB, as in the real-volume check.
const MAX_ENTRY_ARRAY: usize = 1 << 20;

/// The most bad GPT entries warned about one by one.
const MAX_ENTRY_WARNINGS: u32 = 16;

/// The size in bytes of one logical block of the disk, as the VHDX states it: 512 or 4,096
/// (`vhdkit` refuses anything else).
fn block_size(disk: &vhdkit::disk::Image<VhdxFile>) -> usize {
    disk.logical_sector_size() as usize
}

/// The number of logical blocks of the disk.
fn disk_blocks(disk: &vhdkit::disk::Image<VhdxFile>) -> u64 {
    disk.virtual_size() / u64::from(disk.logical_sector_size())
}

struct VhdxFile(PosFile);

impl vhdkit::ByteSource for VhdxFile {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), vhdkit::Error> {
        self.0.read_exact_at(offset, buf).map_err(|e| match e {
            ReadFail::Truncated => vhdkit::Error::Truncated,
            ReadFail::Io => vhdkit::Error::Source,
        })
    }
}

fn vhdx_failure(e: &vhdkit::Error) -> Failure {
    if matches!(e, vhdkit::Error::Source) {
        Failure::io(format!("vhdx: {e}"))
    } else {
        Failure::bad(format!("vhdx: {e}"))
    }
}

/// Only the file failing is an I/O error; anything else is a bad image (exit code 2, not 3).
const fn read_failure(e: &vhdkit::Error) -> Error {
    match *e {
        vhdkit::Error::Truncated => Error::Truncated,
        vhdkit::Error::Invalid(what) => Error::Invalid(what),
        vhdkit::Error::Unsupported(what) => Error::Unsupported(what),
        vhdkit::Error::Corrupt(what) => Error::Corrupt(what),
        vhdkit::Error::Limit(what) => Error::Limit(what),
        vhdkit::Error::Source => Error::Source,
    }
}

/// One partition of a virtual disk, as an `ntfskit` byte source.
pub struct Partition {
    disk: vhdkit::disk::Image<VhdxFile>,
    offset: u64,
    len: u64,
}

impl Partition {
    pub const fn offset(&self) -> u64 {
        self.offset
    }
}

impl ByteSource for Partition {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(Error::Truncated)?;
        if end > self.len {
            return Err(Error::Truncated);
        }
        self.disk
            .read_at(self.offset + offset, buf)
            .map_err(|e| read_failure(&e))
    }
}

/// One GPT copy whose header and entry-array CRCs passed.
struct Gpt {
    header: Header,
    /// The whole logical block that holds the header.
    block: Vec<u8>,
    array: Vec<u8>,
}

/// Read the GPT header at `lba` and its entry array, and check both CRCs. The one allocation is
/// sized only after `entry_array_range` has held it to [`MAX_ENTRY_ARRAY`].
fn read_gpt(disk: &vhdkit::disk::Image<VhdxFile>, lba: u64) -> Result<Gpt, Failure> {
    let read = |lba: u64, buf: &mut [u8]| {
        let at = lba
            .checked_mul(u64::from(disk.logical_sector_size()))
            .ok_or_else(|| Failure::bad("offset overflows"))?;
        disk.read_at(at, buf).map_err(|e| vhdx_failure(&e))
    };
    // Say which of the two structures was refused; an I/O error keeps its exit code.
    let in_part = |part: &str, f: Failure| Failure {
        message: format!("{part}: {}", f.message),
        ..f
    };
    let bad = |e: diskkit::gpt::Error| Failure::bad(e.to_string());

    let mut block = vec![0u8; block_size(disk)];
    let header = read(lba, &mut block)
        .and_then(|()| {
            let header = Header::parse(&block, lba).map_err(bad)?;
            header.verify_header_crc(&block).map_err(bad)?;
            Ok(header)
        })
        .map_err(|f| in_part("header", f))?;
    let array = header
        .entry_array_range(MAX_ENTRY_ARRAY)
        .map_err(bad)
        .and_then(|range| {
            let mut array = vec![0u8; range.end];
            read(header.partition_entry_lba, &mut array)?;
            header
                .verify_array_crc(&array, MAX_ENTRY_ARRAY)
                .map_err(bad)?;
            Ok(array)
        })
        .map_err(|f| in_part("entries", f))?;
    Ok(Gpt {
        header,
        block,
        array,
    })
}

/// The backup copy: the header in the disk's last logical block. Beyond the CRCs, `diskkit`'s
/// `examine` requires `AlternateLBA` to name LBA 1 and the array to lie between `LastUsableLBA`
/// and this header.
fn read_backup_gpt(disk: &vhdkit::disk::Image<VhdxFile>) -> Result<Gpt, Failure> {
    let blocks = disk_blocks(disk);
    let last = blocks
        .checked_sub(1)
        .ok_or_else(|| Failure::bad("header: the disk is too small"))?;
    let gpt = read_gpt(disk, last)?;
    let copy = diskkit::gpt::Copy {
        block: &gpt.block,
        array: &gpt.array,
    };
    diskkit::gpt::examine(None, Some(copy), blocks, block_size(disk), MAX_ENTRY_ARRAY)
        .backup
        .map_err(|e| Failure::bad(format!("header: {e}")))?;
    Ok(gpt)
}

/// Refuse to use the backup GPT unless LBA 0 holds a protective MBR.
fn require_protective_mbr(disk: &vhdkit::disk::Image<VhdxFile>) -> Result<(), Failure> {
    // The MBR is the first 512 bytes of LBA 0 whatever the block size; its LBAs count blocks.
    let mut block = [0u8; diskkit::mbr::SECTOR_LEN];
    disk.read_at(0, &mut block).map_err(|e| {
        let f = vhdx_failure(&e);
        Failure {
            message: format!("not used: LBA 0: {}", f.message),
            ..f
        }
    })?;
    let mbr = diskkit::mbr::Sector::parse(&block)
        .and_then(|sector| sector.validate(disk_blocks(disk)))
        .map_err(|e| Failure::bad(format!("not used: LBA 0: {e}")))?;
    if mbr.protective().is_none() {
        return Err(Failure::bad("not used: LBA 0 holds no protective MBR"));
    }
    Ok(())
}

/// The primary GPT, or else the backup with a warning on stderr.
fn load_gpt(disk: &vhdkit::disk::Image<VhdxFile>) -> Result<Gpt, Failure> {
    let primary = match read_gpt(disk, 1) {
        Ok(gpt) => return Ok(gpt),
        // The file could not be read: not a fault of the primary copy.
        Err(f) if f.code == 3 => return Err(f),
        Err(f) => f.message,
    };
    match require_protective_mbr(disk).and_then(|()| read_backup_gpt(disk)) {
        Ok(gpt) => {
            eprintln!("ntfskit: warning: primary GPT {primary}; using the backup GPT");
            Ok(gpt)
        }
        Err(f) => Err(Failure {
            message: format!("gpt primary {primary}; backup {}", f.message),
            ..f
        }),
    }
}

/// Open `path` as a VHDX and select the partition.
pub fn open(path: &Path, selection: PartSel) -> Result<Partition, Failure> {
    let file = PosFile::open(path)?;
    let disk = vhdkit::disk::Image::open(VhdxFile(file), &vhdkit::disk::OpenOptions::new())
        .map_err(|e| vhdx_failure(&e))?;
    let Gpt { header, array, .. } = load_gpt(&disk)?;
    let mut chosen: Option<(u64, u64)> = None;
    let mut used = 0u32;
    let mut bad = 0u32;
    for entry in header
        .entries(&array, MAX_ENTRY_ARRAY)
        .map_err(|e| Failure::bad(format!("gpt entries: {e}")))?
    {
        used += 1;
        let range = entry.map_err(|e| e.to_string()).and_then(|entry| {
            let block = u64::from(disk.logical_sector_size());
            diskkit::part::ByteRange::from_gpt(&entry, block, disk.virtual_size())
                .map_err(|e| e.to_string())
        });
        let r = match range {
            Ok(r) => r,
            Err(e) if matches!(selection, PartSel::Nth(n) if n == used) => {
                return Err(Failure::bad(format!("gpt entry {used}: {e}")));
            }
            Err(e) => {
                bad += 1;
                if bad <= MAX_ENTRY_WARNINGS {
                    eprintln!("ntfskit: warning: gpt entry {used}: {e}; skipped");
                }
                continue;
            }
        };
        match selection {
            PartSel::Nth(n) if n == used => chosen = Some((r.offset, r.len)),
            PartSel::Largest if chosen.is_none_or(|(_, l)| r.len > l) => {
                chosen = Some((r.offset, r.len));
            }
            _ => {}
        }
    }
    if bad > MAX_ENTRY_WARNINGS {
        eprintln!(
            "ntfskit: warning: {} more bad gpt entries",
            bad - MAX_ENTRY_WARNINGS
        );
    }
    let (offset, len) = chosen.ok_or_else(|| {
        Failure::bad(format!(
            "no such partition ({used} used GPT entries on the disk)"
        ))
    })?;
    Ok(Partition { disk, offset, len })
}
