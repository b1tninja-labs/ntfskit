//! The `hostile` and `noio` rows of `ROADMAP.md`.
//!
//! Every image here is **derived** (see `tests/common`), then damaged; none is a capture. The
//! allocation bounds are measured by the separate `ntfskit-allocprobe` crate (it needs a counting
//! global allocator, which needs `unsafe`); this file shows that each crafted input is refused with
//! the expected error and that sweeps over the structures never panic.

mod common;
mod crafted;
mod volimg;

use ntfskit::attr::{self, AttrType};
use ntfskit::boot::BOOT_SECTOR_SIZE;
use ntfskit::index::{ENTRY_LAST, IndexRecordHeader, IndexRoot, MAX_ENTRIES_PER_NODE};
use ntfskit::volume::{Stream, Volume};
use ntfskit::{ByteSource, Error, lznt1};

fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// A source that claims the full length but holds only a prefix, as a truncated image file whose
/// container still reports the original size would.
struct Lying {
    data: Vec<u8>,
    claimed: u64,
}

impl ByteSource for Lying {
    fn len(&self) -> u64 {
        self.claimed
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(Error::Truncated)?;
        if end > self.data.len() as u64 {
            return Err(Error::Truncated);
        }
        let start = usize::try_from(offset).map_err(|_| Error::Truncated)?;
        buf.copy_from_slice(&self.data[start..start + buf.len()]);
        Ok(())
    }
}

/// What a sweep saw, so a sweep that never got past `open` is a failure and not a pass.
#[derive(Default, Debug)]
struct Tally {
    runs: u32,
    opened: u32,
    records: u32,
    streams: u32,
    reads: u32,
}

/// Read `stream` through `source` in a few ways and check that every `Ok` is consistent.
fn check_stream<S: ByteSource + ?Sized>(stream: &Stream, source: &S, tally: &mut Tally) {
    let size = stream.size();
    tally.streams += 1;
    let len = usize::try_from(size.min(4096)).unwrap();
    // The whole prefix, then the same bytes as two pieces: an Ok read is a pure function of the bytes.
    let mut whole = vec![0xAAu8; len];
    if stream.read_at(source, 0, &mut whole).is_ok() {
        tally.reads += 1;
        let half = len / 2;
        let mut a = vec![0x55u8; half];
        let mut b = vec![0x55u8; len - half];
        let ra = stream.read_at(source, 0, &mut a);
        let rb = stream.read_at(source, half as u64, &mut b);
        assert!(
            ra.is_ok() && rb.is_ok(),
            "a read that worked in one piece failed in two"
        );
        assert_eq!(&whole[..half], &a[..]);
        assert_eq!(&whole[half..], &b[..]);
    }
    // The tail and the middle: Ok or Err, never a panic.
    let mut tail = vec![0u8; usize::try_from(size.min(100)).unwrap()];
    let _ = stream.read_at(source, size - tail.len() as u64, &mut tail);
    let mut mid = vec![0u8; usize::try_from((size / 2).min(1000)).unwrap()];
    let _ = stream.read_at(source, size / 4, &mut mid);
    // Past the end is always an error, whatever the size.
    let mut one = [0u8; 1];
    assert!(stream.read_at(source, size, &mut one).is_err());
    assert!(stream.read_at(source, u64::MAX, &mut one).is_err());
    assert!(stream.read_at(source, u64::MAX - 3, &mut [0u8; 8]).is_err());
}

/// The whole path: open, read records, walk attributes, build streams, read them.
fn exercise<S: ByteSource>(source: S, tally: &mut Tally) {
    tally.runs += 1;
    let Ok(vol) = Volume::open(source) else {
        return;
    };
    tally.opened += 1;
    let boot = vol.boot();
    let record_size = u64::from(boot.mft_record_size());
    assert!(record_size.is_power_of_two() && (512..=65_536).contains(&record_size));
    assert!(boot.volume_size() <= vol.source().len());
    assert!(boot.cluster_size().is_power_of_two());
    let mft_size = vol.mft().size();
    for index in [
        0,
        1,
        2,
        3,
        4,
        5,
        6,
        7,
        8,
        1 << 20,
        u64::MAX / 1024 + 1,
        u64::MAX,
    ] {
        let Ok(record) = vol.read_record(index) else {
            continue;
        };
        tally.records += 1;
        // An Ok record lies wholly inside the MFT stream and is exactly one record long.
        assert!((u128::from(index) + 1) * u128::from(record_size) <= u128::from(mft_size));
        assert_eq!(record.bytes().len() as u64, record_size);
        assert!(record.bytes_in_use() <= record.bytes().len());
        assert!(record.attributes_region().len() <= record.bytes().len());
        for item in attr::walk(record.attributes_region()) {
            let Ok(attribute) = item else { continue };
            assert!(attribute.bytes().len() <= record.bytes().len());
            if let Ok(stream) = Stream::from_attribute(&attribute, boot) {
                check_stream(&stream, vol.source(), tally);
            }
        }
        for name in ["", "ads"] {
            if let Ok(Some(stream)) = vol.stream(&record, AttrType::Data, name) {
                check_stream(&stream, vol.source(), tally);
            }
        }
    }
}

/// Flip each bit of `img[range]` in turn, run the whole path, and put the bit back.
fn flip_sweep(img: &mut [u8], range: std::ops::Range<usize>, tally: &mut Tally) {
    for at in range {
        for bit in 0..8 {
            img[at] ^= 1 << bit;
            exercise(&*img, tally);
            img[at] ^= 1 << bit;
        }
    }
}

#[test]
fn truncation_and_bitflip_sweep_never_panics() {
    let pristine = common::image();

    // The undamaged image must get all the way through, or the sweeps below prove nothing.
    let mut base = Tally::default();
    exercise(&pristine[..], &mut base);
    assert!(
        base.opened == 1 && base.records >= 4 && base.streams >= 4 && base.reads >= 4,
        "{base:?}"
    );

    // A stream shorter than its clusters: the real size, not the allocation, ends a read.
    let mut short = pristine.clone();
    put64(
        &mut short,
        common::MFT_LCN * common::CLUSTER + 2 * 1024 + 0x38 + 48,
        3000,
    );
    // The initialized size may not exceed the real size.
    put64(
        &mut short,
        common::MFT_LCN * common::CLUSTER + 2 * 1024 + 0x38 + 56,
        3000,
    );
    let vol = Volume::open(&short[..]).unwrap();
    let rec = vol.read_record(2).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    assert_eq!(s.size(), 3000);
    let mut b = [0u8; 2];
    assert!(s.read_at(vol.source(), 2998, &mut b).is_ok());
    assert!(s.read_at(vol.source(), 2999, &mut b).is_err());
    assert!(s.read_at(vol.source(), 3000, &mut b[..1]).is_err());

    // Truncation at every structure boundary: -1, 0 and +1 around each.
    let mut cuts: Vec<usize> = vec![0, 3, 11, 13, 40, 48, 56, 64, 68, 72, 510, BOOT_SECTOR_SIZE];
    for rec in 0..8 {
        let start = common::MFT_LCN * common::CLUSTER + rec * 1024;
        for inner in [0, 4, 0x30, 0x38, 510, 1022, 1024] {
            cuts.push(start + inner);
        }
    }
    for lcn in [15, 16, 17, 18, 19, 20, 21, 128] {
        cuts.push(lcn * common::CLUSTER);
    }
    cuts.push(pristine.len());
    let record0_end = common::MFT_LCN * common::CLUSTER + 1024;
    let mut shorter = Tally::default();
    let mut lying = Tally::default();
    for cut in cuts {
        for len in [cut.saturating_sub(1), cut, cut + 1] {
            let len = len.min(pristine.len());
            let prefix = &pristine[..len];
            exercise(prefix, &mut shorter);
            let lie = || Lying {
                data: prefix.to_vec(),
                claimed: pristine.len() as u64,
            };
            exercise(lie(), &mut lying);
            // A volume shorter than its boot sector claims is never opened from a plain slice.
            if len < pristine.len() {
                assert!(
                    Volume::open(prefix).is_err(),
                    "opened a volume cut at {len}"
                );
            }
            // A source that claims the full length but lacks record 0 cannot open either.
            if len < record0_end {
                assert!(
                    Volume::open(lie()).is_err(),
                    "opened a lying source cut at {len}"
                );
            }
        }
    }
    assert!(shorter.opened >= 1, "{shorter:?}");
    assert!(lying.opened >= 1 && lying.records >= 1, "{lying:?}");

    // Every bit of the boot sector and of each used MFT record.
    let mut img = pristine.clone();
    let mut flipped = Tally::default();
    flip_sweep(&mut img, 0..BOOT_SECTOR_SIZE, &mut flipped);
    for rec in 0..4 {
        let start = common::MFT_LCN * common::CLUSTER + rec * 1024;
        flip_sweep(&mut img, start..start + 1024, &mut flipped);
    }
    assert_eq!(img, pristine, "the sweep must restore every bit it flips");
    assert_eq!(flipped.runs, (512 + 4 * 1024) * 8);
    // Many flips are harmless (padding, ignored fields) and many are refused: both paths are walked.
    assert!(flipped.opened > flipped.runs / 2, "{flipped:?}");
    assert!(flipped.opened < flipped.runs, "{flipped:?}");
    assert!(flipped.streams > flipped.runs, "{flipped:?}");

    index_sweeps();
    lznt1_sweeps();
}

/// An index entry: reference, key, flags, optional sub-node VCN.
fn entry(reference: u64, key: &[u8], flags: u32, vcn: Option<u64>) -> Vec<u8> {
    let mut len = (16 + key.len()).div_ceil(8) * 8;
    if vcn.is_some() {
        len += 8;
    }
    let mut e = vec![0u8; len];
    put64(&mut e, 0, reference);
    put16(&mut e, 8, u16::try_from(len).unwrap());
    put16(&mut e, 10, u16::try_from(key.len()).unwrap());
    put32(&mut e, 12, flags);
    e[16..16 + key.len()].copy_from_slice(key);
    if let Some(v) = vcn {
        put64(&mut e, len - 8, v);
    }
    e
}

fn index_root(entries: &[Vec<u8>]) -> Vec<u8> {
    let body = entries.concat();
    let total = u32::try_from(16 + body.len()).unwrap();
    let mut v = vec![0u8; 32];
    put32(&mut v, 0, 0x30);
    put32(&mut v, 4, 1);
    put32(&mut v, 8, 4096);
    v[12] = 1;
    put32(&mut v, 16, 16);
    put32(&mut v, 20, total);
    put32(&mut v, 24, total);
    v.extend(body);
    v
}

fn index_record(entries: &[Vec<u8>]) -> Vec<u8> {
    let body = entries.concat();
    let mut v = vec![0u8; 4096];
    v[..4].copy_from_slice(b"INDX");
    put16(&mut v, 4, 40);
    put16(&mut v, 6, 9);
    put64(&mut v, 16, 3);
    put32(&mut v, 24, 16);
    put32(&mut v, 28, u32::try_from(16 + body.len()).unwrap());
    put32(&mut v, 32, 4096 - 24);
    v[40..40 + body.len()].copy_from_slice(&body);
    v
}

/// Walk an entry iterator to its end and check the bounds the crate promises.
fn drain(entries: ntfskit::index::Entries<'_>, buf_len: usize) -> usize {
    let mut n = 0;
    let mut errors = 0;
    for item in entries {
        n += 1;
        match item {
            Ok(e) => {
                assert!(usize::from(e.length) <= buf_len);
                if let Some(k) = e.key {
                    assert!(k.len() <= buf_len);
                }
            }
            Err(_) => errors += 1,
        }
        assert!(n <= MAX_ENTRIES_PER_NODE + 1, "iterator did not stop");
    }
    assert!(errors <= 1, "an error ends the iterator");
    n
}

fn index_sweeps() {
    let entries = [
        entry(5, b"abcdefgh", 0, None),
        entry(6, b"xy", 1, Some(7)),
        entry(0, &[], ENTRY_LAST, None),
    ];
    let root = index_root(&entries);
    let rec = index_record(&entries);
    assert_eq!(
        drain(IndexRoot::parse(&root).unwrap().entries(), root.len()),
        3
    );
    let mut parsed = 0;
    // Every bit of the root value and of the record's header and entries, and every cut of both.
    let mut buf = root.clone();
    for at in 0..buf.len() {
        for bit in 0..8 {
            buf[at] ^= 1 << bit;
            if let Ok(r) = IndexRoot::parse(&buf) {
                parsed += 1;
                drain(r.entries(), buf.len());
            }
            buf[at] ^= 1 << bit;
        }
    }
    for len in 0..root.len() {
        assert!(IndexRoot::parse(&root[..len]).is_err());
    }
    let mut buf = rec.clone();
    for at in 0..40 + 3 * 32 {
        for bit in 0..8 {
            buf[at] ^= 1 << bit;
            if let Ok(h) = IndexRecordHeader::parse(&buf) {
                parsed += 1;
                drain(h.entries(&buf), buf.len());
            }
            buf[at] ^= 1 << bit;
        }
    }
    for len in (0..rec.len()).step_by(7) {
        if let Ok(h) = IndexRecordHeader::parse(&rec[..len]) {
            drain(h.entries(&rec[..len]), len);
        }
    }
    assert!(parsed > 100, "{parsed}");
}

fn lznt1_sweeps() {
    // [MS-XCA] 3.3, the 59-byte compressed output.
    const SPEC: [u8; 59] = [
        0x38, 0xb0, 0x88, 0x46, 0x23, 0x20, 0x00, 0x20, 0x47, 0x20, 0x41, 0x00, 0x10, 0xa2, 0x47,
        0x01, 0xa0, 0x45, 0x20, 0x44, 0x00, 0x08, 0x45, 0x01, 0x50, 0x79, 0x00, 0xc0, 0x45, 0x20,
        0x05, 0x24, 0x13, 0x88, 0x05, 0xb4, 0x02, 0x4a, 0x44, 0xef, 0x03, 0x58, 0x02, 0x8c, 0x09,
        0x16, 0x01, 0x48, 0x45, 0x00, 0xbe, 0x00, 0x9e, 0x00, 0x04, 0x01, 0x18, 0x90, 0x00,
    ];
    assert_eq!(lznt1::decompress(&SPEC, 1 << 20).unwrap().len(), 142);
    let mut ok = 0;
    let mut buf = SPEC;
    for at in 0..buf.len() {
        for bit in 0..8 {
            buf[at] ^= 1 << bit;
            for limit in [0, 100, 4096, usize::MAX] {
                if let Ok(out) = lznt1::decompress(&buf, limit) {
                    assert!(out.len() <= limit);
                    ok += 1;
                }
            }
            if let Ok(out) = lznt1::decompress_unit(&buf, 8192) {
                assert_eq!(out.len(), 8192);
            }
            buf[at] ^= 1 << bit;
        }
    }
    for len in 0..SPEC.len() {
        let _ = lznt1::decompress(&SPEC[..len], usize::MAX);
    }
    assert!(ok > 50, "{ok}");
}

#[test]
fn crafted_counts_and_lengths_error_without_allocating() {
    // The table is shared with `ntfskit-allocprobe`, which runs it under a counting allocator and
    // bounds the largest single allocation and the peak of each case. Here each case must end in
    // the stated error (or succeed, where marked): none may panic or abort.
    let cases = crafted::cases();
    assert!(cases.len() >= 80, "{} cases", cases.len());
    let mut refused = 0;
    let mut failures = Vec::new();
    for case in &cases {
        let got = crafted::run(&case.input);
        let ok = match (case.expect, &got) {
            (crafted::Expect::Ok, Ok(())) => true,
            (crafted::Expect::Err(k), Err(e)) => crafted::kind(e) == k,
            _ => false,
        };
        refused += u32::from(got.is_err());
        if !ok {
            failures.push(format!(
                "{}: expected {:?}, got {got:?}",
                case.name, case.expect
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(refused >= 70, "{refused} refusals");
}

#[test]
fn core_has_no_io_and_no_unsafe() {
    // The crate is `no_std`; this also greps `src/` for I/O, clock, randomness and `unsafe`.
    let banned = [
        "std::fs",
        "std::net",
        "std::io",
        "std::time",
        "SystemTime",
        "Instant::now",
        "rand::",
        "getrandom",
        "unsafe ",
        "unsafe{",
    ];
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            files += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            for line in text.lines() {
                let code = line.split("//").next().unwrap_or("");
                for b in banned {
                    assert!(!code.contains(b), "{}: `{b}` in `{line}`", path.display());
                }
            }
        }
    }
    assert!(files >= 10);
    let lib = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs"),
    )
    .unwrap();
    assert!(lib.contains("#![no_std]"));
}

#[test]
fn dirty_volume_is_reported_not_replayed() {
    use ntfskit::attr::AttrType;
    let dirty = volimg::image_with_volume_record(&[common::resident(
        0x70,
        "",
        &volimg::volume_information(3, 1, 0x4001),
    )]);
    let before = dirty.clone();
    let vol = Volume::open(&dirty[..]).unwrap();
    assert_eq!(vol.is_dirty(), Ok(true));
    let info = vol.volume_info().unwrap();
    assert_eq!((info.major, info.minor), (3, 1));
    assert_eq!(info.flags.bits(), 0x4001);
    assert!(info.flags.dirty() && info.flags.chkdsk_underway());
    assert!(!info.flags.modified_by_chkdsk());
    // Reporting reads the record and nothing else: the bytes are as they were, `$LogFile` (record
    // 2) is still an ordinary record to the reader, and the volume stays readable.
    assert_eq!(&dirty[..], &before[..]);
    let log = vol.read_record(2).unwrap();
    assert!(vol.stream(&log, AttrType::Data, "").unwrap().is_some());

    let clean = volimg::image_with_volume_record(&[common::resident(
        0x70,
        "",
        &volimg::volume_information(3, 1, 0x8000),
    )]);
    let vol = Volume::open(&clean[..]).unwrap();
    assert_eq!(vol.is_dirty(), Ok(false));
    assert!(vol.volume_flags().unwrap().modified_by_chkdsk());
}

#[test]
fn volume_information_that_is_missing_or_short_is_an_error_not_a_guess() {
    // The shared image's record 3 has no $VOLUME_INFORMATION.
    let img = common::image();
    let vol = Volume::open(&img[..]).unwrap();
    assert!(matches!(vol.is_dirty(), Err(Error::Corrupt(_))));
    // Eleven bytes: one short of the layout.
    let short = volimg::image_with_volume_record(&[common::resident(0x70, "", &[0u8; 11])]);
    let vol = Volume::open(&short[..]).unwrap();
    assert!(matches!(vol.volume_info(), Err(Error::Corrupt(_))));
    // Extra bytes after the twelve are tolerated.
    let mut long = volimg::volume_information(1, 2, 1);
    long.extend_from_slice(&[9; 4]);
    let img = volimg::image_with_volume_record(&[common::resident(0x70, "", &long)]);
    let vol = Volume::open(&img[..]).unwrap();
    assert_eq!(vol.is_dirty(), Ok(true));
    // Non-resident is not supported.
    let nr = common::nonresident(0x70, &[0x11, 0x01, 0x10, 0x00], 0, 1024, 12, 12);
    let img = volimg::image_with_volume_record(&[nr]);
    let vol = Volume::open(&img[..]).unwrap();
    assert!(matches!(vol.volume_info(), Err(Error::Unsupported(_))));
}
