//! Env-gated whole-volume sweep of `ntfskit` against one real Windows volume (see `README.md`).
//!
//! Read-only, positioned reads only. Prints counts, error classes, record numbers and sizes: never a
//! file name, a path or a byte of file content. Streams are summarised by a 64-bit rolling hash that is
//! compared inside one run and dropped. Run it with `--release` (the README has the command).

#![cfg(all(windows, feature = "image"))]
#![allow(clippy::too_many_lines, clippy::struct_excessive_bools)] // sweeps are long straight-line surveys

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::os::windows::fs::FileExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Instant;

use ntfskit::Error;
use ntfskit::attr::{self, AttrType, Form};
use ntfskit::dir::Directory;
use ntfskit::filename::{FileName, Namespace};
use ntfskit::path::{self, UpCase};
use ntfskit::volume::{Stream, Volume};

// ---------------------------------------------------------------------------------------------
// Harness (the same chain as real_volume.rs: VHDX -> GPT -> partition).
// ---------------------------------------------------------------------------------------------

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

struct Partition<'a> {
    disk: &'a Disk,
    offset: u64,
    len: u64,
}

impl ntfskit::ByteSource for Partition<'_> {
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
            .map_err(|_| Error::Source)
    }
}

fn open_disk(path: &Path) -> Disk {
    let file = std::fs::OpenOptions::new().read(true).open(path).unwrap();
    let len = file.metadata().unwrap().len();
    vhdkit::disk::Image::open(FileSource { file, len }, &vhdkit::disk::OpenOptions::new())
        .unwrap_or_else(|e| panic!("open vhdx: {e:?}"))
}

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
        if best.is_none_or(|(_, l)| r.len > l) {
            best = Some((r.offset, r.len));
        }
    }
    best.expect("a partition")
}

/// Open the volume named by `NTFSKIT_REAL_IMAGE` and run `f`; `None` when the variable is unset.
fn with_volume<R>(f: impl FnOnce(&Volume<Partition<'_>>, &UpCase, u64) -> R) -> Option<R> {
    let Some(path) = std::env::var_os("NTFSKIT_REAL_IMAGE") else {
        eprintln!("NTFSKIT_REAL_IMAGE not set: skipped");
        return None;
    };
    let disk = open_disk(Path::new(&path));
    let (offset, len) = largest_partition(&disk);
    let part = Partition {
        disk: &disk,
        offset,
        len,
    };
    let vol = Volume::open(part).unwrap_or_else(|e| panic!("Volume::open: {e:?}"));
    let up = UpCase::load(&vol).unwrap_or_else(|e| panic!("UpCase::load: {e:?}"));
    let records = vol.mft().size() / u64::from(vol.boot().mft_record_size());
    Some(f(&vol, &up, records))
}

// ---------------------------------------------------------------------------------------------
// Bookkeeping: error classes with counts and a few record numbers each.
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Classes(BTreeMap<String, (u64, Vec<u64>)>);

impl Classes {
    fn add(&mut self, key: String, record: u64) {
        let e = self.0.entry(key).or_default();
        e.0 += 1;
        if e.1.len() < 5 {
            e.1.push(record);
        }
    }
    fn err(&mut self, phase: &str, e: &Error, record: u64) {
        self.add(format!("{phase}: {e:?}"), record);
    }
    fn total(&self) -> u64 {
        self.0.values().map(|v| v.0).sum()
    }
    fn print(&self, title: &str) {
        eprintln!(
            "--- {title}: {} events in {} classes",
            self.total(),
            self.0.len()
        );
        for (k, (n, ex)) in &self.0 {
            eprintln!("    {n:>8}  {k}  (e.g. records {ex:?})");
        }
    }
    /// Events whose class does not start with one of the `allowed` prefixes.
    fn unexpected(&self, allowed: &[&str]) -> u64 {
        self.0
            .iter()
            .filter(|(k, _)| !allowed.iter().any(|a| k.starts_with(a)))
            .map(|(_, v)| v.0)
            .sum()
    }
}

/// Run `f`, turning a panic into `None` and a recorded `PANIC` event.
fn guarded<R>(classes: &mut Classes, what: &str, record: u64, f: impl FnOnce() -> R) -> Option<R> {
    if let Ok(r) = catch_unwind(AssertUnwindSafe(f)) {
        Some(r)
    } else {
        classes.add(format!("PANIC in {what}"), record);
        None
    }
}

/// FNV-1a over a byte slice, continuing from `h`.
fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
const FNV_INIT: u64 = 0xcbf2_9ce4_8422_2325;

/// A deterministic generator (`SplitMix64`).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

// ---------------------------------------------------------------------------------------------
// One pass over the MFT: what each record is.
// ---------------------------------------------------------------------------------------------

struct Info {
    index: u64,
    sequence: u16,
    dir: bool,
    /// Zero base reference (a base record).
    base: bool,
    has_list: bool,
    /// Named attributes in this record: (type code, name).
    named: Vec<(u32, String)>,
    /// Real size of the unnamed `$DATA` when it is in this record.
    data_real: Option<u64>,
    /// The best `$FILE_NAME` in this record: parent reference, real size, namespace, name units.
    fname: Option<(u64, u64, Namespace, Vec<u16>)>,
    /// Number of `$FILE_NAME` attributes in this record.
    names: usize,
    reparse: bool,
    encrypted: bool,
    sparse: bool,
}

fn rank(ns: Namespace) -> u8 {
    match ns {
        Namespace::Win32 | Namespace::Win32AndDos => 3,
        Namespace::Posix => 2,
        Namespace::Dos => 1,
        Namespace::Unknown(_) => 0,
    }
}

fn scan(vol: &Volume<Partition<'_>>, records: u64, errs: &mut Classes) -> Vec<Info> {
    scan_with(vol, records, errs).0
}

/// As [`scan`], and the base records owning a compressed non-resident attribute (also from extension records).
fn scan_with(
    vol: &Volume<Partition<'_>>,
    records: u64,
    errs: &mut Classes,
) -> (Vec<Info>, Vec<u64>) {
    let mut out = Vec::new();
    let mut compressed = Vec::new();
    for i in 0..records {
        let r = match vol.read_record(i) {
            Ok(r) => r,
            Err(e) => {
                // Say what the unreadable record is: all zero, a BAAD marker, or something else.
                let mut raw = vec![0u8; 1024];
                let what = match vol.mft().read_at(vol.source(), i * 1024, &mut raw) {
                    Ok(()) if raw.iter().all(|&b| b == 0) => "all zero",
                    Ok(()) if &raw[..4] == b"BAAD" => "BAAD marker",
                    Ok(()) if &raw[..4] == b"FILE" => "FILE signature, rest damaged",
                    Ok(()) => "other bytes",
                    Err(_) => "unreadable",
                };
                errs.err(&format!("read_record ({what})"), &e, i);
                continue;
            }
        };
        if !r.in_use() {
            continue;
        }
        let mut info = Info {
            index: i,
            sequence: r.sequence(),
            dir: r.is_directory(),
            base: r.base_reference().to_u64() == 0,
            has_list: false,
            named: Vec::new(),
            data_real: None,
            fname: None,
            names: 0,
            reparse: false,
            encrypted: false,
            sparse: false,
        };
        for a in attr::walk(r.attributes_region()) {
            let Ok(a) = a else {
                errs.add("scan: attribute walk error".into(), i);
                break;
            };
            if matches!(a.form(), Form::NonResident { .. }) && a.flags().compressed() {
                compressed.push(if info.base {
                    i
                } else {
                    r.base_reference().index()
                });
            }
            info.encrypted |= a.flags().encrypted();
            info.sparse |= a.flags().sparse();
            match a.attr_type() {
                AttrType::AttributeList => info.has_list = true,
                AttrType::ReparsePoint => info.reparse = true,
                AttrType::FileName => {
                    let name = match a.form() {
                        Form::Resident { value, .. } => FileName::parse(value).ok(),
                        Form::NonResident { .. } => None,
                    };
                    if let Some(f) = name {
                        info.names += 1;
                        if info
                            .fname
                            .as_ref()
                            .is_none_or(|(_, _, ns, _)| rank(f.namespace) > rank(*ns))
                        {
                            info.fname =
                                Some((f.parent, f.real, f.namespace, f.name.units().collect()));
                        }
                    }
                }
                AttrType::Data if a.name().is_empty() => {
                    info.data_real = Some(match a.form() {
                        Form::Resident { value, .. } => value.len() as u64,
                        Form::NonResident {
                            first_vcn, real, ..
                        } => {
                            if first_vcn == 0 {
                                real
                            } else {
                                continue;
                            }
                        }
                    });
                }
                _ => {}
            }
            if !a.name().is_empty() {
                info.named.push((a.type_code(), a.name().to_string_lossy()));
            }
        }
        out.push(info);
    }
    (out, compressed)
}

// ---------------------------------------------------------------------------------------------
// (a) every directory: open, list, order, references, lookup.
// ---------------------------------------------------------------------------------------------

#[test]
fn sweep_a_directories() {
    let t0 = Instant::now();
    with_volume(|vol, up, records| {
        let mut errs = Classes::default();
        let infos = scan(vol, records, &mut errs);
        let mut ev = Classes::default();
        let (mut dirs, mut ok, mut entries) = (0u64, 0u64, 0u64);
        let (mut bad_dirs, mut bad_pairs, mut empty) = (0u64, 0u64, 0u64);
        let (mut ref_out, mut fast_miss, mut fast_wrong, mut lookups) = (0u64, 0u64, 0u64, 0u64);
        let mut ns_count: BTreeMap<String, u64> = BTreeMap::new();
        let mut biggest = (0usize, 0u64);
        for info in infos.iter().filter(|i| i.dir && i.base) {
            dirs += 1;
            let i = info.index;
            let Some(opened) = guarded(&mut ev, "Directory::open", i, || Directory::open(vol, i))
            else {
                continue;
            };
            let dir = match opened {
                Ok(d) => d,
                Err(e) => {
                    ev.err("open", &e, i);
                    continue;
                }
            };
            let Some(listed) = guarded(&mut ev, "Directory::list", i, || dir.list()) else {
                continue;
            };
            let list = match listed {
                Ok(l) => l,
                Err(e) => {
                    ev.err("list", &e, i);
                    continue;
                }
            };
            ok += 1;
            entries += list.len() as u64;
            if list.is_empty() {
                empty += 1;
            }
            if list.len() > biggest.0 {
                biggest = (list.len(), i);
            }
            let mut names: Vec<Vec<u16>> = Vec::with_capacity(list.len());
            for e in &list {
                if e.reference().index() >= records {
                    ref_out += 1;
                }
                match e.file_name() {
                    Ok(f) => {
                        *ns_count.entry(format!("{:?}", f.namespace)).or_default() += 1;
                        names.push(f.name.units().collect());
                    }
                    Err(err) => {
                        ev.err("entry file_name", &err, i);
                        names.push(Vec::new());
                    }
                }
            }
            let v = names
                .windows(2)
                .filter(|w| up.compare(&w[0], &w[1]) == Ordering::Greater)
                .count() as u64;
            if v > 0 {
                bad_dirs += 1;
                bad_pairs += v;
                ev.add(format!("ORDER violations in {v} pairs"), i);
            }
            // The ordered descent finds first, middle and last entries (no scan fallback).
            if !list.is_empty() {
                for k in [0, list.len() / 2, list.len() - 1] {
                    lookups += 1;
                    let want = list[k].reference().to_u64();
                    match path::lookup_fast(&dir, up, &names[k]) {
                        Ok(Some(e)) => {
                            // Names that fold equal may belong to a DOS/Win32 pair of one file only.
                            if e.reference().to_u64() != want {
                                fast_wrong += 1;
                                ev.add("lookup_fast returned another file".into(), i);
                            }
                        }
                        Ok(None) => {
                            fast_miss += 1;
                            ev.add("lookup_fast missed a listed entry".into(), i);
                        }
                        Err(e) => ev.err("lookup_fast", &e, i),
                    }
                }
            }
        }
        errs.print("scan");
        ev.print("directories");
        eprintln!(
            "directory records {dirs}: opened and listed {ok}; entries {entries}; empty {empty}; \
             largest {} entries (record {}); directories with order violations {bad_dirs} ({bad_pairs} pairs); \
             entry references past the MFT {ref_out}; lookups {lookups} (fast miss {fast_miss}, wrong {fast_wrong}); \
             namespaces {ns_count:?}",
            biggest.0, biggest.1
        );
        eprintln!("sweep_a took {:?}", t0.elapsed());
        assert_eq!(bad_pairs, 0, "listing order is the $UpCase order");
        assert_eq!(ref_out, 0, "every entry reference lies inside the MFT");
        assert_eq!(fast_miss + fast_wrong, 0);
        assert_eq!(
            ev.unexpected(&[]),
            0,
            "no directory fails to open or list (see the classes above)"
        );
    });
}

// ---------------------------------------------------------------------------------------------
// (b) + (c) streams.
// ---------------------------------------------------------------------------------------------

const EDGE: u64 = 64 * 1024;
const WHOLE_CAP: u64 = 64 << 20;

fn ty_of(code: u32) -> AttrType {
    AttrType::from_code(code)
}

/// Read the first and last [`EDGE`] bytes; returns a hash of what was read.
fn read_edges(
    vol: &Volume<Partition<'_>>,
    s: &Stream,
    classes: &mut Classes,
    phase: &str,
    rec: u64,
) -> u64 {
    let size = s.size();
    let mut h = FNV_INIT;
    if size == 0 {
        return h;
    }
    let n = size.min(EDGE);
    for off in [0, size - n] {
        let mut buf = vec![0u8; usize::try_from(n).unwrap()];
        match s.read_at(vol.source(), off, &mut buf) {
            Ok(()) => h = fnv(h, &buf),
            Err(e) => classes.err(phase, &e, rec),
        }
    }
    h
}

/// Read the whole stream in one call and again in 4,093-byte pieces; the two hashes must agree.
fn double_read(
    vol: &Volume<Partition<'_>>,
    s: &Stream,
    classes: &mut Classes,
    phase: &str,
    rec: u64,
) -> bool {
    let size = s.size();
    let mut big = vec![0u8; usize::try_from(size).unwrap()];
    if let Err(e) = s.read_at(vol.source(), 0, &mut big) {
        classes.err(&format!("{phase} whole"), &e, rec);
        return false;
    }
    let h1 = fnv(FNV_INIT, &big);
    let mut h2 = FNV_INIT;
    let mut piece = vec![0u8; 4093];
    let mut off = 0u64;
    while off < size {
        let n = usize::try_from((size - off).min(4093)).unwrap();
        if let Err(e) = s.read_at(vol.source(), off, &mut piece[..n]) {
            classes.err(&format!("{phase} pieces"), &e, rec);
            return false;
        }
        h2 = fnv(h2, &piece[..n]);
        off += n as u64;
    }
    if h1 != h2 {
        classes.add(format!("{phase}: whole and 4093-byte reads differ"), rec);
        return false;
    }
    true
}

#[test]
fn sweep_b_streams() {
    let t0 = Instant::now();
    with_volume(|vol, _up, records| {
        let mut errs = Classes::default();
        let (infos, compressed_bases) = scan_with(vol, records, &mut errs);
        errs.print("scan");
        let cands: Vec<&Info> = infos.iter().filter(|i| i.base && !i.dir).collect();
        // Default: about a third of the files (well over 20,000); `NTFSKIT_SWEEP_STRIDE=1` reads them all.
        let stride = std::env::var("NTFSKIT_SWEEP_STRIDE")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| (cands.len() / 22_000).max(1));
        let mut sample: Vec<&Info> = Vec::new();
        for (k, c) in cands.iter().enumerate() {
            if c.index < 64 || c.has_list || compressed_bases.contains(&c.index) || k % stride == 0
            {
                sample.push(c);
            }
        }
        // Directories below 64 and every 8th directory join the named-stream check only.
        let dir_sample: Vec<&Info> = infos
            .iter()
            .filter(|i| i.base && i.dir && (i.index < 64 || i.index % 8 == 0))
            .collect();
        eprintln!(
            "in-use base non-directories {}; stride {stride}; sampled {} (with attribute list {}); directories sampled for named streams {}",
            cands.len(),
            sample.len(),
            sample.iter().filter(|i| i.has_list).count(),
            dir_sample.len()
        );

        eprintln!(
            "feature census (in-use base records): reparse point {}, encrypted attribute {}, sparse attribute {}",
            infos.iter().filter(|i| i.base && i.reparse).count(),
            infos.iter().filter(|i| i.base && i.encrypted).count(),
            infos.iter().filter(|i| i.base && i.sparse).count()
        );
        let mut ev = Classes::default();
        let mut stats: BTreeMap<&str, u64> = BTreeMap::new();
        let mut bump = |k: &'static str| *stats.entry(k).or_default() += 1;
        let (mut bytes_read, mut largest) = (0u64, (0u64, 0u64));
        for info in &sample {
            let i = info.index;
            let r = guarded(&mut ev, "stream_of", i, || {
                vol.stream_of(i, AttrType::Data, "")
            });
            let Some(r) = r else { continue };
            let stream = match r {
                Ok(Some(s)) => s,
                Ok(None) => {
                    bump("no unnamed $DATA");
                    continue;
                }
                Err(e) => {
                    ev.err("stream_of", &e, i);
                    continue;
                }
            };
            bump("stream ok");
            let size = stream.size();
            if size > largest.0 {
                largest = (size, i);
            }
            let compressed = stream.extents(0, 0).is_err();
            if compressed {
                bump("compressed stream");
            }
            // (c) sizes: the stream against the unnamed $DATA header of the base record and the $FILE_NAME.
            if info.data_real.is_some_and(|real| real != size) {
                ev.add("SIZE stream != $DATA header real size".into(), i);
            }
            if let Some((_, fn_real, _, _)) = &info.fname {
                if *fn_real == size {
                    bump("size equals $FILE_NAME real");
                } else if *fn_real == 0 {
                    ev.add("size stream != $FILE_NAME real (copy is 0)".into(), i);
                } else {
                    ev.add(
                        "size stream != $FILE_NAME real (copy is non-zero)".into(),
                        i,
                    );
                }
            }
            let h = guarded(&mut ev, "read_edges", i, || {
                let mut inner = Classes::default();
                let h = read_edges(vol, &stream, &mut inner, "read edge", i);
                (h, inner)
            });
            if let Some((_, inner)) = h {
                for (k, (n, _)) in inner.0 {
                    for _ in 0..n {
                        ev.add(k.clone(), i);
                    }
                }
            }
            bytes_read += size.min(EDGE) * 2;
            let want_double =
                (compressed && size < WHOLE_CAP) || (size <= (1 << 20) && i % 16 == 0);
            if want_double {
                let ok = guarded(&mut ev, "double_read", i, || {
                    let mut inner = Classes::default();
                    let ok = double_read(vol, &stream, &mut inner, "double read", i);
                    (ok, inner)
                });
                if let Some((ok, inner)) = ok {
                    for (k, (n, _)) in inner.0 {
                        for _ in 0..n {
                            ev.add(k.clone(), i);
                        }
                    }
                    if ok {
                        bump(if compressed {
                            "compressed whole==pieces"
                        } else {
                            "plain whole==pieces"
                        });
                    }
                }
            }
        }

        // Named streams: any attribute with a name, of the sampled files and some directories.
        let mut named_ok = 0u64;
        let mut named_by_type: BTreeMap<String, u64> = BTreeMap::new();
        for info in sample.iter().chain(dir_sample.iter()) {
            let i = info.index;
            for (code, name) in &info.named {
                if name.contains('\u{fffd}') {
                    ev.add(
                        "named: name has an unpaired surrogate (test skips)".into(),
                        i,
                    );
                    continue;
                }
                let key = format!("{code:#x}");
                let r = guarded(&mut ev, "named stream_of", i, || {
                    vol.stream_of(i, ty_of(*code), name)
                });
                let Some(r) = r else { continue };
                match r {
                    Ok(Some(s)) => {
                        named_ok += 1;
                        *named_by_type.entry(key).or_default() += 1;
                        let mut inner = Classes::default();
                        guarded(&mut ev, "named read", i, || {
                            read_edges(vol, &s, &mut inner, "named read edge", i)
                        });
                        for (k, (n, _)) in inner.0 {
                            for _ in 0..n {
                                ev.add(k.clone(), i);
                            }
                        }
                    }
                    Ok(None) => ev.add(format!("named {code:#x}: stream_of found nothing"), i),
                    Err(e) => ev.err(&format!("named {code:#x} stream_of"), &e, i),
                }
            }
        }
        ev.print("streams");
        eprintln!(
            "stats {stats:?}; edge bytes read {bytes_read}; largest stream {} bytes (record {}); named streams read {named_ok} by type {named_by_type:?}",
            largest.0, largest.1
        );
        eprintln!("sweep_b took {:?}", t0.elapsed());
        assert_eq!(
            ev.unexpected(&[
                // Honest refusals and the known stale size copy are counted, not fatal; anything else is.
                "size stream != $FILE_NAME real",
            ]),
            0,
            "unexpected error classes in the stream sweep"
        );
    });
}

// ---------------------------------------------------------------------------------------------
// (d) path resolution of paths built from $FILE_NAME parents.
// ---------------------------------------------------------------------------------------------

#[test]
fn sweep_d_paths() {
    let t0 = Instant::now();
    with_volume(|vol, up, records| {
        let mut errs = Classes::default();
        let infos = scan(vol, records, &mut errs);
        let by_index: BTreeMap<u64, &Info> = infos.iter().map(|i| (i.index, i)).collect();
        let cands: Vec<&Info> = infos
            .iter()
            .filter(|i| i.base && !i.dir && i.index >= 24 && i.fname.is_some())
            .collect();
        let mut rng = Rng(0x6e74_6673_6b69_7432);
        let mut ev = Classes::default();
        let mut stats: BTreeMap<&str, u64> = BTreeMap::new();
        let mut bump = |k: &'static str| *stats.entry(k).or_default() += 1;
        let mut tried = 0u64;
        let mut attempts = 0u64;
        while tried < 2000 && attempts < 50_000 {
            attempts += 1;
            let pick = cands[usize::try_from(rng.next() % cands.len() as u64).unwrap()];
            let i = pick.index;
            // Walk parents up to the root (record 5).
            let mut parts: Vec<String> = Vec::new();
            let mut cur = pick;
            let mut why: Option<&'static str> = None;
            loop {
                let Some((parent, _, _, name)) = &cur.fname else {
                    why = Some("an ancestor has no $FILE_NAME in its base record");
                    break;
                };
                let text = String::from_utf16_lossy(name);
                if text.contains('\u{fffd}')
                    || text.contains(['\\', '/'])
                    || text == "."
                    || text == ".."
                {
                    why = Some("a name that cannot be a path component");
                    break;
                }
                parts.push(text);
                let pr = ntfskit::record::FileReference::from_u64(*parent);
                if pr.index() == 5 {
                    break;
                }
                let Some(p) = by_index.get(&pr.index()) else {
                    why = Some("parent record not in use");
                    break;
                };
                if !p.dir || p.sequence != pr.sequence() {
                    why = Some("parent is not a directory or its sequence differs");
                    break;
                }
                if parts.len() > 60 {
                    why = Some("path deeper than 60");
                    break;
                }
                cur = p;
            }
            if let Some(w) = why {
                ev.add(format!("skipped: {w}"), i);
                continue;
            }
            parts.reverse();
            let full = format!("\\{}", parts.join("\\"));
            tried += 1;
            let r = guarded(&mut ev, "resolve", i, || path::resolve(vol, up, &full));
            let Some(r) = r else { continue };
            match r {
                Ok(Some(res)) if res.index == i => bump("resolved to the same record"),
                Ok(Some(res)) => {
                    // A hard link sibling: another record is wrong; the same record is the only
                    // acceptable answer for a path made of this record's own name. Distinguish a
                    // record that carries the very same name from a plain mismatch.
                    let same_name = by_index.get(&res.index).is_some_and(|o| {
                        o.fname.as_ref().map(|f| (f.0, &f.3))
                            == pick.fname.as_ref().map(|f| (f.0, &f.3))
                    });
                    if same_name {
                        ev.add(
                            "resolved to a different record with the same parent and name".into(),
                            i,
                        );
                    } else {
                        ev.add("MISMATCH resolved to an unrelated record".into(), i);
                    }
                }
                Ok(None) => ev.add("MISS path built from the volume was not found".into(), i),
                Err(e) => ev.err("resolve", &e, i),
            }
        }
        ev.print("resolve");
        eprintln!(
            "paths tried {tried} (attempts {attempts}); stats {stats:?}; candidates {}",
            cands.len()
        );
        eprintln!("sweep_d took {:?}", t0.elapsed());
        assert!(tried >= 2000, "enough paths were buildable");
        assert_eq!(
            ev.unexpected(&["skipped:", "resolve: Unsupported(\"reparse point\")"]),
            0,
            "unexpected resolve outcomes"
        );
    });
}
