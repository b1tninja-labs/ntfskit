//! Feature `image`: a GPT partition of a VHDX, through `vhdkit` and `diskkit`. These are sibling
//! checkouts (`../../vhdkit`, `../../diskkit`); the default build does not need them.
//!
//! The chain follows `ntfskit-realimage/tests/real_volume.rs`: the VHDX is read by position
//! (`vhdkit`), the GPT header is at LBA 1 and the entry array at `PartitionEntryLBA`, both with
//! 512-byte logical blocks (a 4Kn disk is not handled), and the chosen entry becomes a byte range
//! of the virtual disk.

use std::path::Path;

use ntfskit::{ByteSource, Error};

use crate::Failure;
use crate::source::{PartSel, PosFile, ReadFail};

/// The largest GPT entry array read: 1 MiB, as in the real-volume check.
const MAX_ENTRY_ARRAY: usize = 1 << 20;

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

/// Open `path` as a VHDX and select the partition.
pub fn open(path: &Path, selection: PartSel) -> Result<Partition, Failure> {
    let file = PosFile::open(path)?;
    let disk = vhdkit::disk::Image::open(VhdxFile(file), &vhdkit::disk::OpenOptions::new())
        .map_err(|e| vhdx_failure(&e))?;
    let mut block = [0u8; 512];
    disk.read_at(512, &mut block)
        .map_err(|e| vhdx_failure(&e))?;
    let header = diskkit::gpt::Header::parse(&block, 1)
        .map_err(|e| Failure::bad(format!("gpt header: {e}")))?;
    header
        .verify_header_crc(&block)
        .map_err(|e| Failure::bad(format!("gpt header: {e}")))?;
    let range = header
        .entry_array_range(MAX_ENTRY_ARRAY)
        .map_err(|e| Failure::bad(format!("gpt entries: {e}")))?;
    let mut array = vec![0u8; range.end];
    let at = header
        .partition_entry_lba
        .checked_mul(512)
        .ok_or_else(|| Failure::bad("gpt entries: array offset overflows"))?;
    disk.read_at(at, &mut array).map_err(|e| vhdx_failure(&e))?;
    header
        .verify_array_crc(&array, MAX_ENTRY_ARRAY)
        .map_err(|e| Failure::bad(format!("gpt entries: {e}")))?;
    let mut chosen: Option<(u64, u64)> = None;
    let mut used = 0u32;
    for entry in header
        .entries(&array, MAX_ENTRY_ARRAY)
        .map_err(|e| Failure::bad(format!("gpt entries: {e}")))?
    {
        let entry = entry.map_err(|e| Failure::bad(format!("gpt entry: {e}")))?;
        let r = diskkit::part::ByteRange::from_gpt(&entry, 512, disk.virtual_size())
            .map_err(|e| Failure::bad(format!("gpt entry: {e}")))?;
        used += 1;
        match selection {
            PartSel::Nth(n) if n == used => chosen = Some((r.offset, r.len)),
            PartSel::Largest if chosen.is_none_or(|(_, l)| r.len > l) => {
                chosen = Some((r.offset, r.len));
            }
            _ => {}
        }
    }
    let (offset, len) = chosen.ok_or_else(|| {
        Failure::bad(format!(
            "no such partition ({used} used GPT entries on the disk)"
        ))
    })?;
    Ok(Partition { disk, offset, len })
}
