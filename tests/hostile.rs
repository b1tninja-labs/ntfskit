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
use ntfskit::dir::Directory;
use ntfskit::index::{ENTRY_LAST, IndexRecordHeader, IndexRoot, MAX_ENTRIES_PER_NODE};
use ntfskit::path::{self, UpCase};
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
    /// `stream_of` calls that returned a stream.
    of_streams: u32,
    /// Directories opened and listed in full.
    dirs: u32,
    /// Names found by `lookup` or `lookup_with`.
    found: u32,
    /// Paths resolved to a record.
    resolved: u32,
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
    walk_volume(&vol, tally);
}

/// The names the directory and path calls look for: ones the derived images hold, and one they do
/// not.
const LOOKUPS: [&str; 5] = ["alpha", "mmm", "zzz", "Windows", "nope"];

/// The records of the derived images that are directories (the directory, list and path images).
const DIRECTORY_RECORDS: [u64; 8] = [1, 2, 3, 5, 20, 24, 25, 26];

/// The paths [`walk_volume`] resolves; the first three exist in the path image.
const PATHS: [&str; 5] = [
    r"\Windows\System32\config\SYSTEM",
    "/windows/system32/CONFIG",
    r"\Misc\scr\a",
    r"\Windows\nope",
    r"\Windows\..\x",
];

/// The calls above the record layer: `stream_of`, the directory index and path resolution. Each
/// may fail; none may panic, and every `Ok` has to be consistent.
fn walk_volume<S: ByteSource>(vol: &Volume<S>, tally: &mut Tally) {
    let mft_records = vol.mft().size() / u64::from(vol.boot().mft_record_size());
    for index in [0u64, 1, 2, 3, 4, 5, u64::MAX] {
        for (ty, name) in [
            (AttrType::Data, ""),
            (AttrType::Data, "ads"),
            (AttrType::AttributeList, ""),
        ] {
            match vol.stream_of(index, ty, name) {
                Ok(Some(stream)) => {
                    assert!(index < mft_records, "a stream from a record past the MFT");
                    // Only a record in use and not an extension record serves a stream.
                    let record = vol.read_record(index).unwrap();
                    assert!(record.in_use());
                    assert_eq!(record.base_reference().index(), 0);
                    tally.of_streams += 1;
                    // One short read and the past-the-end refusal; `check_stream` is for the
                    // streams of `exercise`'s own loop above.
                    let mut head = vec![0u8; usize::try_from(stream.size().min(64)).unwrap()];
                    let _ = stream.read_at(vol.source(), 0, &mut head);
                    assert!(
                        stream
                            .read_at(vol.source(), stream.size(), &mut [0u8; 1])
                            .is_err()
                    );
                }
                Ok(None) => assert!(index < mft_records),
                Err(_) => {}
            }
        }
    }
    for index in DIRECTORY_RECORDS {
        let Ok(directory) = Directory::open(vol, index) else {
            continue;
        };
        if let Ok(entries) = directory.list() {
            tally.dirs += 1;
            for entry in &entries {
                // A listed entry's key parses or errors; its reference is a 48-bit index.
                let _ = entry.file_name();
                assert!(entry.reference().index() < 1 << 48);
            }
        }
        for name in LOOKUPS {
            let units: Vec<u16> = name.encode_utf16().collect();
            if let Ok(Some(entry)) = directory.lookup(&units) {
                tally.found += 1;
                assert_eq!(entry.file_name().unwrap().name.to_string_lossy(), name);
            }
            if let Ok(Some(_)) = directory.lookup_with(&units, <[u16]>::cmp) {
                tally.found += 1;
            }
        }
    }
    let upcase = UpCase::ascii();
    for p in PATHS {
        if let Ok(Some(resolved)) = path::resolve(vol, &upcase, p) {
            tally.resolved += 1;
            assert!(resolved.index < mft_records);
            assert!(resolved.record.in_use());
        }
        let _ = path::read_file(vol, &upcase, p, 1 << 16);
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

/// Flip every bit of `img[range]` and cut the image at each of `cuts` (-1, 0, +1), running the
/// whole path each time.
fn damage(img: &[u8], ranges: &[std::ops::Range<usize>], cuts: &[usize], tally: &mut Tally) {
    let mut work = img.to_vec();
    for range in ranges {
        flip_sweep(&mut work, range.clone(), tally);
    }
    assert_eq!(work, img, "the sweep must restore every bit it flips");
    for cut in cuts {
        for len in [cut.saturating_sub(1), *cut, cut + 1] {
            exercise(&img[..len.min(img.len())], tally);
        }
    }
}

/// `stream_of`, the directory index and path resolution under the same bit flips and cuts, on the
/// images that have the records for them: the directory image (small, branch and sector
/// directories), the list image (a stream split over an extension record, with the list resident
/// and in clusters) and the path image. Each sweep first checks the undamaged image gets through
/// every call, so a sweep that never reached the calls is a failure and not a pass.
#[test]
fn directory_list_and_path_calls_survive_flips_and_cuts() {
    // The bytes of each record that are flipped: its header, update sequence array, attribute
    // headers and the start of the index root (a full 1,024-byte record per record would take
    // minutes in a debug build).
    const HEAD: usize = 288;
    let mft = common::MFT_LCN * common::CLUSTER;

    // Directory image: records 1 to 4, and the branch directory's INDX records (first 256 bytes of
    // each: header and entries).
    let dirs = common::dir_image();
    let mut base = Tally::default();
    exercise(&dirs[..], &mut base);
    assert!(base.dirs >= 3 && base.found >= 6, "{base:?}");
    let mut ranges: Vec<std::ops::Range<usize>> = (1..5)
        .map(|r| mft + r * 1024..mft + r * 1024 + HEAD)
        .collect();
    for vcn in [0usize, 4, 8] {
        let at = common::BRANCH_ALLOC_LCN * common::CLUSTER + vcn * common::CLUSTER;
        ranges.push(at..at + 192);
    }
    let sector = common::SECTOR_ALLOC_LCN * common::CLUSTER;
    ranges.push(sector..sector + 128);
    ranges.push(sector + 512..sector + 512 + 128);
    let cuts = [
        mft + 1024,
        mft + 2 * 1024,
        mft + 3 * 1024,
        mft + 4 * 1024,
        common::BRANCH_ALLOC_LCN * common::CLUSTER,
        common::BRANCH_ALLOC_LCN * common::CLUSTER + 4096,
        common::SECTOR_ALLOC_LCN * common::CLUSTER,
        common::SECTOR_ALLOC_LCN * common::CLUSTER + 512,
    ];
    let mut t = Tally::default();
    damage(&dirs, &ranges, &cuts, &mut t);
    assert!(t.dirs > t.runs / 2 && t.found > t.runs, "{t:?}");

    // The 4Kn directory image.
    let wide = volimg::wide_dir_image();
    let mut base = Tally::default();
    exercise(&wide[..], &mut base);
    assert!(base.dirs == 1, "{base:?}");
    let at = 2 * volimg::WIDE_CLUSTER;
    let mut t = Tally::default();
    damage(
        &wide,
        &[
            volimg::WIDE_CLUSTER + 1024..volimg::WIDE_CLUSTER + 1024 + HEAD,
            at..at + 192,
            at + 4096..at + 4096 + 192,
        ],
        &[at, at + 4096],
        &mut t,
    );
    assert!(t.dirs > 0, "{t:?}");

    // List images: the extension record's list in the base record and in clusters.
    for nonresident in [false, true] {
        let cfg = common::ListCfg {
            list_nonresident: nonresident,
            ..common::ListCfg::default()
        };
        let img = common::list_image(&cfg);
        let mut base = Tally::default();
        exercise(&img[..], &mut base);
        assert!(base.of_streams >= 6, "{base:?}");
        let mut ranges = vec![
            mft + 4 * 1024..mft + 4 * 1024 + HEAD,
            mft + 5 * 1024..mft + 5 * 1024 + HEAD,
        ];
        if nonresident {
            ranges.push(40 * common::CLUSTER..40 * common::CLUSTER + 64);
        }
        let mut t = Tally::default();
        damage(
            &img,
            &ranges,
            &[mft + 4 * 1024, mft + 5 * 1024, mft + 6 * 1024],
            &mut t,
        );
        assert!(t.of_streams > t.runs, "{t:?}");
    }

    // Path image: the root, the Windows chain, `Misc` and `scr` (records 5, 23, 24, 25, 26, 20).
    let paths = common::path_image();
    let pmft = 100 * common::CLUSTER;
    let mut base = Tally::default();
    exercise(&paths[..], &mut base);
    assert!(base.resolved >= 3 && base.dirs >= 5, "{base:?}");
    let ranges: Vec<std::ops::Range<usize>> = [5usize, 24, 25, 26]
        .iter()
        .map(|r| pmft + r * 1024..pmft + r * 1024 + HEAD)
        .collect();
    let cuts: Vec<usize> = [5usize, 20, 24, 25, 26, 27]
        .iter()
        .map(|r| pmft + r * 1024)
        .collect();
    let mut t = Tally::default();
    damage(&paths, &ranges, &cuts, &mut t);
    assert!(t.resolved > 0 && t.dirs > 0, "{t:?}");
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
