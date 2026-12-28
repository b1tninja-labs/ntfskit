//! Env-gated check of `ntfskit` against one real Windows volume (see `README.md`).
//!
//! Read-only, positioned reads only. Prints structure facts, never file content.

#![cfg(all(windows, feature = "image"))]
#![allow(clippy::too_many_lines)] // long survey tests print structure facts one after another

use std::os::windows::fs::FileExt;
use std::path::Path;

use ntfskit::attr::{self, AttrType, Form};
use ntfskit::path::{self, UpCase};
use ntfskit::volume::Volume;

/// The VHDX file, read through `seek_read` (no mapping, no writes).
struct FileSource {
    file: std::fs::File,
    len: u64,
}

impl vhdkit::ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), vhdkit::Error> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(vhdkit::Error::Truncated)?;
        if end > self.len {
            return Err(vhdkit::Error::Truncated);
        }
        let mut done = 0;
        while done < buf.len() {
            let n = self
                .file
                .seek_read(&mut buf[done..], offset + done as u64)
                .map_err(|_| vhdkit::Error::Source)?;
            if n == 0 {
                return Err(vhdkit::Error::Truncated);
            }
            done += n;
        }
        Ok(())
    }
}

type Disk = vhdkit::disk::Image<FileSource>;

/// A byte range of the virtual disk, as an `ntfskit` source.
struct Partition<'a> {
    disk: &'a Disk,
    offset: u64,
    len: u64,
}

impl ntfskit::ByteSource for Partition<'_> {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ntfskit::Error> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(ntfskit::Error::Truncated)?;
        if end > self.len {
            return Err(ntfskit::Error::Truncated);
        }
        self.disk
            .read_at(self.offset + offset, buf)
            .map_err(|_| ntfskit::Error::Source)
    }
}

fn open_disk(path: &Path) -> Disk {
    let file = std::fs::OpenOptions::new().read(true).open(path).unwrap();
    let len = file.metadata().unwrap().len();
    vhdkit::disk::Image::open(FileSource { file, len }, &vhdkit::disk::OpenOptions::new())
        .unwrap_or_else(|e| panic!("open vhdx: {e:?}"))
}

/// The largest GPT partition of the disk (the Windows volume of an evaluation image).
fn largest_partition(disk: &Disk) -> (u64, u64) {
    let mut block = [0u8; 512];
    disk.read_at(512, &mut block).unwrap();
    let header = diskkit::gpt::Header::parse(&block, 1).unwrap();
    let range = header.entry_array_range(1 << 20).unwrap();
    let mut array = vec![0u8; range.end];
    disk.read_at(header.partition_entry_lba * 512, &mut array)
        .unwrap();
    let mut best: Option<(u64, u64)> = None;
    for entry in header.entries(&array, 1 << 20).unwrap() {
        let e = entry.unwrap();
        let r = diskkit::part::ByteRange::from_gpt(&e, 512, disk.virtual_size()).unwrap();
        eprintln!(
            "gpt entry: start {} end {} bytes {} name {:?}",
            e.starting_lba,
            e.ending_lba,
            r.len,
            String::from_utf16_lossy(e.name_units())
        );
        if best.is_none_or(|(_, l)| r.len > l) {
            best = Some((r.offset, r.len));
        }
    }
    best.expect("a partition")
}

#[test]
fn real_windows_volume_reaches_the_system_hive_signature() {
    let Some(path) = std::env::var_os("NTFSKIT_REAL_IMAGE") else {
        eprintln!("NTFSKIT_REAL_IMAGE not set: skipped");
        return;
    };
    let disk = open_disk(Path::new(&path));
    let (offset, len) = largest_partition(&disk);
    let part = Partition {
        disk: &disk,
        offset,
        len,
    };
    let vol = Volume::open(&part).unwrap_or_else(|e| panic!("Volume::open: {e:?}"));
    let b = vol.boot();
    eprintln!(
        "boot: bps {} spc {} cluster {} total_sectors {} mft_lcn {} mirror_lcn {} record {} index_record {}",
        b.bytes_per_sector(),
        b.sectors_per_cluster(),
        b.cluster_size(),
        b.total_sectors(),
        b.mft_lcn(),
        b.mft_mirror_lcn(),
        b.mft_record_size(),
        b.index_record_size()
    );
    eprintln!("mft size {}", vol.mft().size());
    // Settled by the real bytes: the volume holds 1,024-byte records and 4 KiB clusters on 512-byte sectors, and
    // `total_sectors` excludes the backup boot sector (the partition is one sector longer).
    assert_eq!(
        (b.bytes_per_sector(), b.cluster_size(), b.mft_record_size()),
        (512, 4096, 1024)
    );
    assert_eq!(b.total_sectors() + 1, len / 512);
    // Record 0 and the system files: structure facts only.
    for i in 0..12u64 {
        match vol.read_record(i) {
            Ok(r) => {
                let mut types = Vec::new();
                for a in attr::walk(r.attributes_region()) {
                    match a {
                        Ok(a) => types.push(format!(
                            "{:#x}{}",
                            a.type_code(),
                            match a.form() {
                                Form::Resident { .. } => "r",
                                Form::NonResident { .. } => "n",
                            }
                        )),
                        Err(e) => types.push(format!("ERR {e:?}")),
                    }
                }
                eprintln!(
                    "record {i}: seq {} flags {:#x} first_attr {:#x} in_use {} alloc {} base {} attrs {}",
                    r.sequence(),
                    r.flags(),
                    r.first_attribute_offset(),
                    r.bytes_in_use(),
                    r.bytes_allocated(),
                    r.base_reference().to_u64(),
                    types.join(" ")
                );
            }
            Err(e) => eprintln!("record {i}: ERR {e:?}"),
        }
    }
    eprintln!("mirror: {:?}", vol.mirror_report().states());
    assert!(
        !vol.mirror_report().differs(),
        "$MFTMirr equals the first records of $MFT"
    );
    let info = vol.volume_info().unwrap();
    eprintln!("volume info: {info:?}");
    assert_eq!((info.major, info.minor), (3, 1));
    assert!(!vol.is_dirty().unwrap());
    let upcase = UpCase::load(&vol).unwrap_or_else(|e| panic!("UpCase::load: {e:?}"));
    let resolved = path::resolve(&vol, &upcase, "\\Windows\\System32\\config\\SYSTEM")
        .unwrap_or_else(|e| panic!("resolve: {e:?}"))
        .expect("SYSTEM hive found");
    eprintln!("SYSTEM is record {}", resolved.index);
    let stream = vol
        .stream_of(resolved.index, AttrType::Data, "")
        .unwrap()
        .expect("default data stream");
    eprintln!("SYSTEM size {}", stream.size());
    let mut sig = [0u8; 4];
    stream.read_at(vol.source(), 0, &mut sig).unwrap();
    assert_eq!(&sig, b"regf", "registry hive signature");
}

/// Counts of structure facts over the whole MFT of the real volume. No names or contents are printed.
#[test]
fn real_windows_volume_structure_survey() {
    use std::collections::BTreeMap;
    let Some(path) = std::env::var_os("NTFSKIT_REAL_IMAGE") else {
        eprintln!("NTFSKIT_REAL_IMAGE not set: skipped");
        return;
    };
    let disk = open_disk(Path::new(&path));
    let (offset, len) = largest_partition(&disk);
    let part = Partition {
        disk: &disk,
        offset,
        len,
    };
    let vol = Volume::open(&part).unwrap();
    let mut raw = [0u8; 512];
    ntfskit::ByteSource::read_at(&part, 0, &mut raw).unwrap();
    eprintln!(
        "boot raw: jump {:02x?} oem {:?} media {:#x} rec_byte {:#x} rec_pad {:02x?} idx_byte {:#x} idx_pad {:02x?} hidden {:02x?} checksum {:02x?} tail {:02x?}",
        &raw[0..3],
        String::from_utf8_lossy(&raw[3..11]),
        raw[21],
        raw[64],
        &raw[65..68],
        raw[68],
        &raw[69..72],
        &raw[28..32],
        &raw[80..84],
        &raw[510..512]
    );
    eprintln!(
        "partition sectors {} boot total_sectors {}",
        len / 512,
        vol.boot().total_sectors()
    );

    let records = vol.mft().size() / u64::from(vol.boot().mft_record_size());
    let count = |m: &mut BTreeMap<String, u64>, k: String| *m.entry(k).or_insert(0) += 1;
    let mut errs: BTreeMap<String, u64> = BTreeMap::new();
    let mut rec_flags: BTreeMap<String, u64> = BTreeMap::new();
    let mut attr_flags: BTreeMap<String, u64> = BTreeMap::new();
    let mut ns: BTreeMap<String, u64> = BTreeMap::new();
    let mut si_len: BTreeMap<String, u64> = BTreeMap::new();
    let mut cu: BTreeMap<String, u64> = BTreeMap::new();
    let mut lists = 0u64;
    let mut base_nonzero = 0u64;
    let mut types: BTreeMap<String, u64> = BTreeMap::new();
    let mut first_attr: BTreeMap<String, u64> = BTreeMap::new();
    for i in 0..records {
        let r = match vol.read_record(i) {
            Ok(r) => r,
            Err(e) => {
                count(&mut errs, format!("{e:?}"));
                continue;
            }
        };
        count(&mut rec_flags, format!("{:#x}", r.flags()));
        count(
            &mut first_attr,
            format!("{:#x}", r.first_attribute_offset()),
        );
        if r.base_reference().to_u64() != 0 {
            base_nonzero += 1;
        }
        for a in attr::walk(r.attributes_region()) {
            let Ok(a) = a else {
                count(&mut errs, "attr walk error".into());
                continue;
            };
            count(&mut types, format!("{:#x}", a.type_code()));
            count(
                &mut attr_flags,
                format!(
                    "{:#x}/{}/{:#x}",
                    a.type_code(),
                    matches!(a.form(), Form::Resident { .. }),
                    a.flags().bits()
                ),
            );
            if a.type_code() == 0x20 {
                lists += 1;
            }
            match a.form() {
                Form::Resident { value, .. } => {
                    if a.type_code() == 0x10 {
                        count(&mut si_len, format!("{}", value.len()));
                    }
                    if a.type_code() == 0x30 {
                        if let Ok(f) = ntfskit::filename::FileName::parse(value) {
                            count(&mut ns, format!("{:?}", f.namespace));
                        }
                    }
                }
                Form::NonResident {
                    compression_unit,
                    total_allocated,
                    ..
                } => {
                    count(
                        &mut cu,
                        format!(
                            "{compression_unit} total_alloc_some={}",
                            total_allocated.is_some()
                        ),
                    );
                }
            }
        }
    }
    eprintln!("records {records}; errors {errs:?}");
    eprintln!("record flags {rec_flags:?}");
    eprintln!("first attribute offsets {first_attr:?}");
    eprintln!("base reference non-zero records {base_nonzero}; attribute lists {lists}");
    eprintln!("attribute types {types:?}");
    eprintln!("type/resident/flags {attr_flags:?}");
    eprintln!("$FILE_NAME namespaces {ns:?}");
    eprintln!("$STANDARD_INFORMATION value lengths {si_len:?}");
    eprintln!("non-resident compression unit {cu:?}");
}

/// Index, `$UpCase`, special flags and compressed streams on the real volume (structure facts only).
#[test]
fn real_windows_volume_index_upcase_and_compression() {
    use std::cmp::Ordering;
    let Some(path) = std::env::var_os("NTFSKIT_REAL_IMAGE") else {
        eprintln!("NTFSKIT_REAL_IMAGE not set: skipped");
        return;
    };
    let disk = open_disk(Path::new(&path));
    let (offset, len) = largest_partition(&disk);
    let part = Partition {
        disk: &disk,
        offset,
        len,
    };
    let vol = Volume::open(&part).unwrap();
    let records = vol.mft().size() / u64::from(vol.boot().mft_record_size());

    // Records with the 0x04 / 0x08 flags, and records with a compressed non-resident attribute.
    let mut compressed = Vec::new();
    for i in 0..records {
        let Ok(r) = vol.read_record(i) else { continue };
        if r.flags() & 0xC != 0 {
            let types: Vec<String> = attr::walk(r.attributes_region())
                .filter_map(Result::ok)
                .map(|a| format!("{:#x}", a.type_code()))
                .collect();
            eprintln!(
                "record {i}: flags {:#x} attrs {}",
                r.flags(),
                types.join(" ")
            );
        }
        for a in attr::walk(r.attributes_region()).filter_map(Result::ok) {
            if matches!(a.form(), Form::NonResident { .. }) && a.flags().compressed() {
                compressed.push((i, a.type_code()));
            }
        }
    }
    eprintln!("compressed attributes: {compressed:?}");
    assert!(!compressed.is_empty(), "the volume has compressed streams");
    for (i, ty) in compressed {
        if ty != 0x80 {
            continue;
        }
        // The compressed extent may live in an extension record: ask the base record.
        let base = match vol.read_record(i).map(|r| r.base_reference().index()) {
            Ok(0) | Err(_) => i,
            Ok(b) => b,
        };
        let s = vol.stream_of(base, AttrType::Data, "");
        match s {
            Ok(Some(s)) => {
                let mut buf = vec![0u8; usize::try_from(s.size().min(1 << 22)).unwrap()];
                let r = s.read_at(vol.source(), 0, &mut buf);
                eprintln!(
                    "compressed record {i}: size {} read first {} bytes -> {:?}",
                    s.size(),
                    buf.len(),
                    r
                );
                assert!(r.is_ok(), "a real LZNT1-compressed stream decodes");
            }
            other => eprintln!(
                "compressed record {i}: stream {:?}",
                other.map(|o| o.is_some())
            ),
        }
    }

    // $UpCase.
    let up = UpCase::load(&vol).unwrap();
    let s = vol.stream_of(10, AttrType::Data, "").unwrap().unwrap();
    eprintln!("$UpCase stream size {}", s.size());
    assert_eq!(s.size(), 131_072, "128 KiB: 65,536 two-byte entries");
    let f = |c: u16| up.fold(c);
    eprintln!(
        "fold a {:#x} z {:#x} A {:#x} e-acute {:#x} alpha {:#x} 0x7fff {:#x} 0xffff {:#x}",
        f(0x61),
        f(0x7a),
        f(0x41),
        f(0xe9),
        f(0x3b1),
        f(0x7fff),
        f(0xffff)
    );

    // Root directory index root, raw header bytes (structure only).
    let root_rec = vol.read_record(5).unwrap();
    for a in attr::walk(root_rec.attributes_region()).filter_map(Result::ok) {
        if a.type_code() == 0x90 {
            if let Form::Resident { value, .. } = a.form() {
                eprintln!(
                    "root $INDEX_ROOT name {:?} value len {} header {:02x?}",
                    a.name().to_string_lossy(),
                    value.len(),
                    &value[..32.min(value.len())]
                );
                let first = 16 + u32::from_le_bytes(value[16..20].try_into().unwrap()) as usize;
                eprintln!("first entry header {:02x?}", &value[first..first + 16]);
                // Observed: the clusters-per-record word is 1 followed by zeros, the node flags word is 1, and
                // the last entry's flags word is 3 (sub-node | last), with the padding bytes zero.
                assert_eq!(&value[8..16], &[0, 0x10, 0, 0, 1, 0, 0, 0]);
                assert_eq!(u32::from_le_bytes(value[28..32].try_into().unwrap()), 1);
                assert_eq!(
                    u32::from_le_bytes(value[first + 12..first + 16].try_into().unwrap()),
                    3
                );
            }
        }
    }

    // Directory order against $UpCase folding, on a large directory.
    let sys32 = path::resolve(&vol, &up, r"\Windows\System32")
        .unwrap()
        .unwrap();
    let dir = ntfskit::dir::Directory::open(&vol, sys32.index).unwrap();
    let names: Vec<Vec<u16>> = dir
        .list()
        .unwrap()
        .iter()
        .map(|e| e.file_name().unwrap().name.units().collect())
        .collect();
    let (mut folded_bad, mut binary_bad) = (0u64, 0u64);
    for w in names.windows(2) {
        if up.compare(&w[0], &w[1]) == Ordering::Greater {
            folded_bad += 1;
        }
        if w[0] > w[1] {
            binary_bad += 1;
        }
    }
    eprintln!(
        "System32 entries {} out-of-order pairs: folded {folded_bad} binary {binary_bad}",
        names.len()
    );
    assert!(names.len() > 1000);
    assert_eq!(
        folded_bad, 0,
        "the on-disk order is the $UpCase-folded order"
    );
    assert!(
        binary_bad > 0,
        "a plain binary comparison would not reproduce it"
    );
    let di = dir.index().unwrap();
    let h = di.root();
    eprintln!(
        "System32 index record size {} clusters-per-record raw {} node flags branch {}",
        h.index_record_size,
        h.clusters_per_record_raw,
        h.node.is_branch()
    );
}
