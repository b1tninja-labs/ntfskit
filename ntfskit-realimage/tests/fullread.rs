//! Env-gated full-read check of `ntfskit` against one real Windows volume (see `README.md`).
//!
//! Reads every in-use base record's unnamed `$DATA` stream (and every named stream of the base
//! records) completely, in two buffer shapes, and compares hashes; streams over 512 MiB are read in
//! 66 windows of 1 MiB. Checks `Stream::extents` tiling and, for every stream with a zero extent, a
//! third pass through the extents and direct source reads. Read-only, positioned reads only. Prints
//! counts, error classes, record numbers and sizes: never a file name, a path or a byte of content.
//! Content is hashed (FNV-1a) and dropped. Run it with `--release`.

#![allow(
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::many_single_char_names,
    clippy::too_many_arguments
)]

use std::collections::BTreeMap;
use std::os::windows::fs::FileExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Instant;

use ntfskit::attr::{self, AttrType};
use ntfskit::volume::{ExtentKind, Stream, Volume};
use ntfskit::{ByteSource, Error};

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
fn with_volume<R>(f: impl FnOnce(&Volume<Partition<'_>>, u64) -> R) -> Option<R> {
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
    let records = vol.mft().size() / u64::from(vol.boot().mft_record_size());
    Some(f(&vol, records))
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

/// FNV-1a over a byte slice, continuing from `h`.
fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
const FNV_INIT: u64 = 0xcbf2_9ce4_8422_2325;

// ---------------------------------------------------------------------------------------------
// The full read.
// ---------------------------------------------------------------------------------------------

const WHOLE_CAP: u64 = 512 << 20;
const WINDOW: u64 = 1 << 20;
const BIG: usize = 1 << 20;

/// The byte ranges read for a stream: all of it up to [`WHOLE_CAP`], else first, last and 64 spaced windows.
fn windows(size: u64) -> Vec<(u64, u64)> {
    if size <= WHOLE_CAP {
        return if size == 0 { vec![] } else { vec![(0, size)] };
    }
    let mut w = vec![(0, WINDOW), (size - WINDOW, WINDOW)];
    for k in 0..64u64 {
        w.push(((size - WINDOW) / 63 * k, WINDOW));
    }
    w
}

/// Pass A: every window in 1 MiB reads.
fn pass_a(
    s: &Stream,
    src: &impl ByteSource,
    wins: &[(u64, u64)],
    buf: &mut [u8],
) -> Result<u64, Error> {
    let mut h = FNV_INIT;
    for &(off, len) in wins {
        let mut done = 0;
        while done < len {
            let n = (len - done).min(BIG as u64) as usize;
            s.read_at(src, off + done, &mut buf[..n])?;
            h = fnv(h, &buf[..n]);
            done += n as u64;
        }
    }
    Ok(h)
}

/// Pass B: odd read sizes (4,093 and 65,537 alternating) from a start shifted by the record number.
fn pass_b(
    s: &Stream,
    src: &impl ByteSource,
    wins: &[(u64, u64)],
    buf: &mut [u8],
    rec: u64,
) -> Result<u64, Error> {
    let mut h = FNV_INIT;
    for &(off, len) in wins {
        let mut done = 0u64;
        let mut k = 0u64;
        while done < len {
            let want = if k == 0 {
                1 + rec % 4093
            } else if k % 2 == 1 {
                4093
            } else {
                65_537
            };
            let n = (len - done).min(want) as usize;
            s.read_at(src, off + done, &mut buf[..n])?;
            h = fnv(h, &buf[..n]);
            done += n as u64;
            k += 1;
        }
    }
    Ok(h)
}

#[derive(Default)]
struct Tiling {
    extents: u64,
    zero_extents: u64,
    resident: bool,
}

/// Check that `extents(off, len)` tiles the range exactly: in order, no gap, no overlap, no empty piece,
/// data inside the partition, merged neighbours never of the same mergeable kind.
fn check_tiling(s: &Stream, off: u64, len: u64, part_len: u64) -> Result<Tiling, String> {
    let it = s
        .extents(off, len)
        .map_err(|e| format!("extents() refused: {e:?}"))?;
    let mut pos = off;
    let mut t = Tiling::default();
    let mut prev: Option<ntfskit::volume::Extent> = None;
    for item in it {
        let e = item.map_err(|e| format!("extents iterator error: {e:?}"))?;
        if e.len == 0 {
            return Err("empty extent".into());
        }
        if e.offset != pos {
            return Err(if e.offset < pos {
                "extents overlap".into()
            } else {
                "extents leave a gap".into()
            });
        }
        pos = pos
            .checked_add(e.len)
            .ok_or_else(|| "extent end overflows".to_string())?;
        if pos > off + len {
            return Err("extent runs past the requested range".into());
        }
        match e.kind {
            ExtentKind::Data { lcn_offset } => {
                if lcn_offset
                    .checked_add(e.len)
                    .is_none_or(|end| end > part_len)
                {
                    return Err("data extent outside the partition".into());
                }
            }
            ExtentKind::Zero => t.zero_extents += 1,
            ExtentKind::Resident { start } => {
                t.resident = true;
                if start != e.offset {
                    return Err("resident extent start != offset".into());
                }
            }
        }
        if let Some(p) = prev {
            let mergeable = match (p.kind, e.kind) {
                (ExtentKind::Zero, ExtentKind::Zero) => true,
                (ExtentKind::Data { lcn_offset: a }, ExtentKind::Data { lcn_offset: b }) => {
                    a + p.len == b
                }
                _ => false,
            };
            if mergeable {
                return Err("adjacent extents were not merged".into());
            }
        }
        prev = Some(e);
        t.extents += 1;
    }
    if pos != off + len {
        return Err("extents stop short of the range".into());
    }
    Ok(t)
}

/// Pass C: read through `extents` and the source directly (zeros for Zero extents).
fn pass_c(
    s: &Stream,
    src: &impl ByteSource,
    wins: &[(u64, u64)],
    buf: &mut [u8],
) -> Result<u64, Error> {
    let mut h = FNV_INIT;
    for &(off, len) in wins {
        for item in s.extents(off, len)? {
            let e = item?;
            let mut done = 0u64;
            while done < e.len {
                let n = (e.len - done).min(BIG as u64) as usize;
                match e.kind {
                    ExtentKind::Zero => buf[..n].fill(0),
                    ExtentKind::Data { lcn_offset } => {
                        src.read_at(lcn_offset + done, &mut buf[..n])?;
                    }
                    ExtentKind::Resident { .. } => return Err(Error::Unsupported("resident")),
                }
                h = fnv(h, &buf[..n]);
                done += n as u64;
            }
        }
    }
    Ok(h)
}

#[derive(Default)]
struct Totals {
    streams: u64,
    named_streams: u64,
    resident: u64,
    compressed: u64,
    with_zero: u64,
    windowed: u64,
    bytes_a: u64,
    bytes_b: u64,
    bytes_c: u64,
    extents: u64,
    largest: (u64, u64),
}

fn do_stream(
    vol: &Volume<Partition<'_>>,
    s: &Stream,
    rec: u64,
    label: &str,
    ev: &mut Classes,
    tot: &mut Totals,
    big: &mut [u8],
    odd: &mut [u8],
) {
    let size = s.size();
    if size > tot.largest.0 {
        tot.largest = (size, rec);
    }
    let wins = windows(size);
    if size > WHOLE_CAP {
        tot.windowed += 1;
    }
    let read: u64 = wins.iter().map(|w| w.1).sum();
    let src = vol.source();
    let compressed = size > 0 && s.extents(0, 0).is_err();
    if compressed {
        tot.compressed += 1;
    }
    let part_len = ByteSource::len(src);
    // Tiling: whole stream (windows for the huge ones) and a middle range.
    let mut zero = false;
    if !compressed && size > 0 {
        for &(off, len) in &wins {
            match check_tiling(s, off, len, part_len) {
                Ok(t) => {
                    tot.extents += t.extents;
                    zero |= t.zero_extents > 0;
                    if t.resident {
                        tot.resident += 1;
                    }
                }
                Err(m) => ev.add(format!("{label} TILING: {m}"), rec),
            }
        }
        if size > 2 {
            if let Err(m) = check_tiling(s, size / 3, size - size / 3 - size / 3, part_len) {
                ev.add(format!("{label} TILING (middle): {m}"), rec);
            }
        }
    }
    if zero {
        tot.with_zero += 1;
    }
    let a = pass_a(s, src, &wins, big);
    let b = pass_b(s, src, &wins, odd, rec);
    tot.bytes_a += read;
    tot.bytes_b += read;
    let ha = match a {
        Ok(h) => Some(h),
        Err(e) => {
            ev.err(&format!("{label} pass A (1 MiB)"), &e, rec);
            None
        }
    };
    let hb = match b {
        Ok(h) => Some(h),
        Err(e) => {
            ev.err(&format!("{label} pass B (odd)"), &e, rec);
            None
        }
    };
    if let (Some(x), Some(y)) = (ha, hb)
        && x != y
    {
        ev.add(format!("{label} MISMATCH pass A != pass B"), rec);
    }
    if zero && !compressed {
        match pass_c(s, src, &wins, big) {
            Ok(hc) => {
                tot.bytes_c += read;
                if let Some(x) = ha
                    && x != hc
                {
                    ev.add(format!("{label} MISMATCH extents pass != read_at"), rec);
                }
            }
            Err(e) => ev.err(&format!("{label} pass C (extents)"), &e, rec),
        }
    }
}

#[test]
fn fullread_every_stream() {
    let t0 = Instant::now();
    with_volume(|vol, records| {
        let mut ev = Classes::default();
        let mut tot = Totals::default();
        let mut big = vec![0u8; BIG];
        let mut odd = vec![0u8; 65_537];
        let (mut bases, mut unreadable, mut no_data) = (0u64, 0u64, 0u64);
        let mut dirs = 0u64;
        for i in 0..records {
            let Ok(r) = vol.read_record(i) else {
                unreadable += 1;
                continue;
            };
            if !r.in_use() || r.base_reference().to_u64() != 0 {
                continue;
            }
            bases += 1;
            let is_dir = r.is_directory();
            if is_dir {
                dirs += 1;
            }
            let mut named: Vec<(u32, String)> = Vec::new();
            for a in attr::walk(r.attributes_region()) {
                let Ok(a) = a else {
                    ev.add("scan: attribute walk error".into(), i);
                    break;
                };
                if !a.name().is_empty() {
                    named.push((a.type_code(), a.name().to_string_lossy()));
                }
            }
            drop(r);
            if !is_dir {
                let res = catch_unwind(AssertUnwindSafe(|| vol.stream_of(i, AttrType::Data, "")));
                match res {
                    Err(_) => ev.add("PANIC in stream_of".into(), i),
                    Ok(Err(e)) => ev.err("stream_of", &e, i),
                    Ok(Ok(None)) => no_data += 1,
                    Ok(Ok(Some(s))) => {
                        tot.streams += 1;
                        let ok = catch_unwind(AssertUnwindSafe(|| {
                            let mut inner = Classes::default();
                            do_stream(vol, &s, i, "data", &mut inner, &mut tot, &mut big, &mut odd);
                            inner
                        }));
                        match ok {
                            Ok(inner) => {
                                for (k, (n, _)) in inner.0 {
                                    for _ in 0..n {
                                        ev.add(k.clone(), i);
                                    }
                                }
                            }
                            Err(_) => ev.add("PANIC in reading a data stream".into(), i),
                        }
                    }
                }
            }
            for (code, name) in named {
                if name.contains('\u{fffd}') {
                    ev.add("named: name has an unpaired surrogate (skipped)".into(), i);
                    continue;
                }
                let res = catch_unwind(AssertUnwindSafe(|| {
                    vol.stream_of(i, AttrType::from_code(code), &name)
                }));
                match res {
                    Err(_) => ev.add("PANIC in named stream_of".into(), i),
                    Ok(Err(e)) => ev.err(&format!("named {code:#x} stream_of"), &e, i),
                    Ok(Ok(None)) => ev.add(format!("named {code:#x}: stream_of found nothing"), i),
                    Ok(Ok(Some(s))) => {
                        tot.named_streams += 1;
                        let label = format!("named {code:#x}");
                        let ok = catch_unwind(AssertUnwindSafe(|| {
                            let mut inner = Classes::default();
                            do_stream(vol, &s, i, &label, &mut inner, &mut tot, &mut big, &mut odd);
                            inner
                        }));
                        match ok {
                            Ok(inner) => {
                                for (k, (n, _)) in inner.0 {
                                    for _ in 0..n {
                                        ev.add(k.clone(), i);
                                    }
                                }
                            }
                            Err(_) => ev.add("PANIC in reading a named stream".into(), i),
                        }
                    }
                }
            }
            if i % 10_000 == 0 {
                eprintln!(
                    "  progress: record {i} of {records}, {:?}, bytes in pass A {}",
                    t0.elapsed(),
                    tot.bytes_a
                );
            }
        }
        ev.print("full read");
        eprintln!(
            "base records {bases} (directories {dirs}); unreadable records {unreadable}; \
             files without unnamed $DATA {no_data}; unnamed $DATA streams {}; named streams {}; \
             compressed {}; with a zero extent (third pass) {}; resident-extent streams {}; \
             windowed (> 512 MiB) {}; extents checked {}; \
             bytes read: pass A {}, pass B {}, pass C {}; largest stream {} bytes (record {})",
            tot.streams,
            tot.named_streams,
            tot.compressed,
            tot.with_zero,
            tot.resident,
            tot.windowed,
            tot.extents,
            tot.bytes_a,
            tot.bytes_b,
            tot.bytes_c,
            tot.largest.0,
            tot.largest.1
        );
        eprintln!("fullread took {:?}", t0.elapsed());
        assert_eq!(
            ev.unexpected(&[]),
            0,
            "unexpected events in the full read (see the classes above)"
        );
    });
}
