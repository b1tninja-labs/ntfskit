//! The crafted-input table shared by `tests/hostile.rs` (every case must be refused with an error,
//! or read without trouble where marked) and by `ntfskit-allocprobe` (the same table under a counting
//! allocator, with a cap on the largest single allocation and on the peak live bytes of each case).
//!
//! Every input is **derived**: built by `tests/common` from the layouts in `docs/sources.md` and
//! then damaged. None is a capture. The including crate must declare `mod common;` at its root.
#![allow(dead_code, clippy::too_many_lines)]

use ntfskit::Error;
use ntfskit::attr::{self, AttrType};
use ntfskit::dir::{self, Directory};
use ntfskit::index::{IndexRecordHeader, IndexRoot, MAX_ENTRIES_PER_NODE};
use ntfskit::lznt1;
use ntfskit::runs::{self, Limits};
use ntfskit::volume::{self, Stream, Volume};

use crate::common;

/// The class of an [`Error`], for tables that say which refusal they expect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Truncated,
    Invalid,
    Unsupported,
    Corrupt,
    Limit,
    Source,
}

/// The class of `e`.
#[must_use]
pub fn kind(e: &Error) -> Kind {
    match e {
        Error::Truncated => Kind::Truncated,
        Error::Invalid(_) => Kind::Invalid,
        Error::Unsupported(_) => Kind::Unsupported,
        Error::Corrupt(_) => Kind::Corrupt,
        Error::Limit(_) => Kind::Limit,
        Error::Source => Kind::Source,
    }
}

/// What a case must do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// Succeeds: a control, or a valid input that is large only in what it declares.
    Ok,
    /// Fails with this class of error.
    Err(Kind),
}

/// The thing a case feeds to the crate.
pub enum Input {
    /// A whole volume: open, read records 0 to 3, build and read their streams.
    Image(Vec<u8>),
    /// A whole volume, then [`Volume::stream_of`] for the unnamed `$DATA` of record `index`.
    StreamOf { img: Vec<u8>, index: u64 },
    /// A whole volume, then [`Directory::open`] on record `index`.
    DirOpen { img: Vec<u8>, index: u64 },
    /// A run list for [`runs::decode`].
    Runs {
        data: Vec<u8>,
        max_runs: usize,
        total_clusters: u64,
    },
    /// LZNT1 input and an output limit.
    Lznt1 { input: Vec<u8>, limit: usize },
    /// LZNT1 input and a unit size.
    Unit { input: Vec<u8>, size: usize },
    /// A `$INDEX_ROOT` value.
    Root(Vec<u8>),
    /// An `INDX` record.
    IndexRecord(Vec<u8>),
}

/// One crafted case.
pub struct Case {
    pub name: String,
    pub input: Input,
    pub expect: Expect,
    /// Largest single allocation allowed, in bytes (the probe crate checks it).
    pub single_cap: u64,
    /// Peak live bytes allowed (the probe crate checks it).
    pub peak_cap: u64,
}

/// Run one case to its first error.
///
/// # Errors
///
/// The crate's own error for the input.
pub fn run(input: &Input) -> Result<(), Error> {
    match input {
        Input::Image(img) => run_image(img),
        Input::StreamOf { img, index } => {
            let vol = Volume::open(img.as_slice())?;
            vol.stream_of(*index, AttrType::Data, "").map(drop)
        }
        Input::DirOpen { img, index } => {
            let vol = Volume::open(img.as_slice())?;
            Directory::open(&vol, *index).map(drop)
        }
        Input::Runs {
            data,
            max_runs,
            total_clusters,
        } => runs::decode(
            data,
            0,
            Limits {
                max_runs: *max_runs,
                total_clusters: *total_clusters,
            },
        )
        .map(drop),
        Input::Lznt1 { input, limit } => lznt1::decompress(input, *limit).map(drop),
        Input::Unit { input, size } => lznt1::decompress_unit(input, *size).map(drop),
        Input::Root(v) => {
            let root = IndexRoot::parse(v)?;
            for e in root.entries() {
                e?;
            }
            Ok(())
        }
        Input::IndexRecord(v) => {
            let head = IndexRecordHeader::parse(v)?;
            for e in head.entries(v) {
                e?;
            }
            Ok(())
        }
    }
}

fn run_image(img: &[u8]) -> Result<(), Error> {
    let vol = Volume::open(img)?;
    for index in 0..4 {
        let record = vol.read_record(index)?;
        for item in attr::walk(record.attributes_region()) {
            let stream = Stream::from_attribute(&item?, vol.boot())?;
            let size = stream.size();
            let n = size.min(512);
            let mut buf = vec![0u8; usize::try_from(n).map_err(|_| Error::Limit("probe"))?];
            stream.read_at(img, 0, &mut buf)?;
            stream.read_at(img, size - n, &mut buf)?;
            stream.read_at(img, (size - n) / 2, &mut buf)?;
        }
    }
    // Far records: only the absence of a panic or a proportional allocation is of interest.
    let _ = vol.read_record(1 << 30);
    let _ = vol.read_record(u64::MAX);
    Ok(())
}

fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// Byte offset of record `slot` in the derived image.
const fn rec_at(slot: usize) -> usize {
    common::MFT_LCN * common::CLUSTER + slot * 1024
}

/// Offset of the first attribute in a record the builder writes.
const ATTR0: usize = 0x38;

fn damaged(f: impl FnOnce(&mut Vec<u8>)) -> Input {
    let mut img = common::image();
    f(&mut img);
    Input::Image(img)
}

/// The image with record `slot` replaced by one holding `attrs`.
fn with_record(slot: usize, attrs: &[Vec<u8>]) -> Input {
    damaged(|img| {
        let at = rec_at(slot);
        img[at..at + 1024].copy_from_slice(&common::record(attrs, true));
    })
}

const KIB: u64 = 1 << 10;
const MIB: u64 = 1 << 20;
/// The caps of a case that holds nothing bigger than a record and a small buffer.
const SMALL: (u64, u64) = (64 * KIB, 256 * KIB);

fn case(name: &str, input: Input, expect: Expect, caps: (u64, u64)) -> Case {
    Case {
        name: name.to_string(),
        input,
        expect,
        single_cap: caps.0,
        peak_cap: caps.1,
    }
}

/// A sparse run of `clusters` clusters: header `0x0N`, N length bytes, no offset.
fn sparse_run(clusters: u64) -> Vec<u8> {
    let mut v = vec![0x08];
    v.extend_from_slice(&clusters.to_le_bytes());
    v.push(0);
    v
}

/// A tiny 0xFFFFFFFF-count style index root: `n` empty 16-byte non-last entries and a last one.
fn index_root_of(entry_count: usize) -> Vec<u8> {
    let mut body = Vec::new();
    for _ in 0..entry_count {
        let mut e = vec![0u8; 16];
        put16(&mut e, 8, 16);
        body.extend(e);
    }
    let mut last = vec![0u8; 16];
    put16(&mut last, 8, 16);
    put32(&mut last, 12, 2);
    body.extend(last);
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

fn index_record_with(patch: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut v = vec![0u8; 4096];
    v[..4].copy_from_slice(b"INDX");
    put16(&mut v, 4, 40);
    put16(&mut v, 6, 9);
    put32(&mut v, 24, 16);
    put32(&mut v, 28, 16 + 16);
    put32(&mut v, 32, 4096 - 24);
    put16(&mut v, 40 + 8, 16);
    put32(&mut v, 40 + 12, 2);
    patch(&mut v);
    v
}

/// The table.
#[must_use]
pub fn cases() -> Vec<Case> {
    use Expect::{Err as E, Ok as Fine};
    let mut v: Vec<Case> = Vec::new();

    v.push(case(
        "control: the derived image",
        Input::Image(common::image()),
        Fine,
        SMALL,
    ));

    // Boot sector: counts and sizes at their extremes.
    for (name, off, bytes, kind) in [
        (
            "total sectors u64::MAX",
            40,
            u64::MAX.to_le_bytes().to_vec(),
            Kind::Invalid,
        ),
        (
            "total sectors 2^63",
            40,
            (1u64 << 63).to_le_bytes().to_vec(),
            Kind::Invalid,
        ),
        (
            "total sectors 2^40 over a 128 KiB source",
            40,
            (1u64 << 40).to_le_bytes().to_vec(),
            Kind::Truncated,
        ),
        (
            "MFT cluster u64::MAX",
            48,
            u64::MAX.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "MFT cluster 2^63",
            48,
            (1u64 << 63).to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "MFT mirror cluster u64::MAX",
            56,
            u64::MAX.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "record size byte 0x7F (127 clusters)",
            64,
            vec![0x7F],
            Kind::Limit,
        ),
        ("record size byte 0x80 (-128)", 64, vec![0x80], Kind::Limit),
        ("record size byte 0xE0 (2^32)", 64, vec![0xE0], Kind::Limit),
        ("record size byte 0x00", 64, vec![0x00], Kind::Invalid),
        (
            "record size byte 0xFF (2 bytes)",
            64,
            vec![0xFF],
            Kind::Invalid,
        ),
        ("index record size byte 0x7F", 68, vec![0x7F], Kind::Limit),
        (
            "bytes per sector 0xFFFF",
            11,
            vec![0xFF, 0xFF],
            Kind::Invalid,
        ),
        ("sectors per cluster 0xFF", 13, vec![0xFF], Kind::Invalid),
        ("sectors per cluster 0", 13, vec![0], Kind::Invalid),
    ] {
        v.push(case(
            &format!("boot: {name}"),
            damaged(|img| img[off..off + bytes.len()].copy_from_slice(&bytes)),
            E(kind),
            SMALL,
        ));
    }

    // A record size that is valid in shape but huge, on a source big enough to hold it: only the
    // 64 KiB cap stands between this field and a 32 MiB allocation.
    v.push(case(
        "boot: 64 clusters of 512 KiB per record on a 64 MiB source",
        {
            let mut img = vec![0u8; 64 << 20];
            img[3..11].copy_from_slice(b"NTFS    ");
            put16(&mut img, 11, 4096);
            img[13] = 128;
            put64(&mut img, 40, (64 << 20) / 4096);
            put64(&mut img, 48, 1);
            put64(&mut img, 56, 2);
            img[64] = 64;
            img[68] = 1;
            img[510] = 0x55;
            img[511] = 0xAA;
            Input::Image(img)
        },
        E(Kind::Limit),
        SMALL,
    ));

    // Record 0 (the $MFT record): header fields.
    for (name, off, bytes, kind) in [
        (
            "bytes in use 0xFFFFFFFF",
            24,
            0xFFFF_FFFFu32.to_le_bytes().to_vec(),
            Kind::Invalid,
        ),
        (
            "bytes allocated 0xFFFFFFFF",
            28,
            0xFFFF_FFFFu32.to_le_bytes().to_vec(),
            Kind::Invalid,
        ),
        (
            "update sequence count 0xFFFF",
            6,
            vec![0xFF, 0xFF],
            Kind::Invalid,
        ),
        (
            "update sequence offset 0xFFFF",
            4,
            vec![0xFF, 0xFF],
            Kind::Truncated,
        ),
        (
            "first attribute offset 0xFFFF",
            20,
            vec![0xFF, 0xFF],
            Kind::Invalid,
        ),
        ("signature BAAD", 0, b"BAAD".to_vec(), Kind::Corrupt),
        ("not in use", 22, vec![0, 0], Kind::Corrupt),
    ] {
        v.push(case(
            &format!("record 0: {name}"),
            damaged(|img| {
                let at = rec_at(0) + off;
                img[at..at + bytes.len()].copy_from_slice(&bytes);
            }),
            E(kind),
            SMALL,
        ));
    }

    // Attribute headers in record 0: lengths, offsets and sizes past anything real.
    for (name, off, bytes, kind) in [
        (
            "attribute length 0xFFFFFFFF",
            4,
            0xFFFF_FFFFu32.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "attribute length 0x7FFFFFF8",
            4,
            0x7FFF_FFF8u32.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "attribute length 0",
            4,
            0u32.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "attribute length 4",
            4,
            4u32.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "attribute type 0xFFFFFFFE",
            0,
            0xFFFF_FFFEu32.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "name length 255, offset 0xFFFF",
            9,
            vec![255, 0xFF, 0xFF],
            Kind::Corrupt,
        ),
        ("non-resident flag 2", 8, vec![2], Kind::Invalid),
        (
            "last VCN u64::MAX",
            24,
            u64::MAX.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "last VCN 2^63",
            24,
            (1u64 << 63).to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        ("runs offset 0xFFFF", 32, vec![0xFF, 0xFF], Kind::Corrupt),
        (
            "allocated size u64::MAX",
            40,
            u64::MAX.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "real size u64::MAX",
            48,
            u64::MAX.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        (
            "initialized size u64::MAX",
            56,
            u64::MAX.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
    ] {
        v.push(case(
            &format!("record 0 attribute: {name}"),
            damaged(|img| {
                let at = rec_at(0) + ATTR0 + off;
                img[at..at + bytes.len()].copy_from_slice(&bytes);
            }),
            E(kind),
            SMALL,
        ));
    }

    // Resident attributes in record 1.
    for (name, off, bytes, kind) in [
        (
            "value length 0xFFFFFFFF",
            16,
            0xFFFF_FFFFu32.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
        ("value offset 0xFFFF", 20, vec![0xFF, 0xFF], Kind::Corrupt),
        (
            "value length 0x7FFFFFFF",
            16,
            0x7FFF_FFFFu32.to_le_bytes().to_vec(),
            Kind::Corrupt,
        ),
    ] {
        v.push(case(
            &format!("record 1 resident: {name}"),
            damaged(|img| {
                let at = rec_at(1) + ATTR0 + off;
                img[at..at + bytes.len()].copy_from_slice(&bytes);
            }),
            E(kind),
            SMALL,
        ));
    }

    // Run lists and sizes in a non-resident stream of record 2.
    let nr = |runs: &[u8], last: u64, alloc: u64, real: u64, init: u64| {
        with_record(
            2,
            &[common::nonresident(0x80, runs, last, alloc, real, init)],
        )
    };
    v.push(case(
        "stream: real size u64::MAX over two runs",
        nr(&[0x11, 0x02, 0x10, 0x00], 1, 2048, u64::MAX, 2048),
        E(Kind::Corrupt),
        SMALL,
    ));
    v.push(case(
        "stream: run length u64::MAX with an LCN",
        nr(
            &[
                0x18, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x10, 0x00,
            ],
            3,
            4096,
            4096,
            4096,
        ),
        E(Kind::Corrupt),
        SMALL,
    ));
    v.push(case(
        "stream: two sparse runs whose VCNs wrap",
        {
            let mut r = sparse_run(u64::MAX);
            r.pop();
            r.extend(sparse_run(2));
            nr(&r, 1, 2048, 2048, 2048)
        },
        E(Kind::Corrupt),
        SMALL,
    ));
    v.push(case(
        "stream: LCN delta that overflows i64",
        nr(
            &[
                0x81, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F, 0x81, 0x01, 0xFF, 0xFF,
                0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F, 0x00,
            ],
            1,
            2048,
            2048,
            2048,
        ),
        E(Kind::Corrupt),
        SMALL,
    ));
    v.push(case(
        "stream: negative first LCN",
        nr(&[0x11, 0x01, 0xFF, 0x00], 0, 1024, 1024, 1024),
        E(Kind::Corrupt),
        SMALL,
    ));
    v.push(case(
        "stream: run length zero",
        nr(&[0x11, 0x00, 0x10, 0x00], 0, 1024, 1024, 1024),
        E(Kind::Invalid),
        SMALL,
    ));
    v.push(case(
        "stream: field widths 15 and 15",
        nr(&[0xFF, 0x01, 0x10, 0x00], 0, 1024, 1024, 1024),
        E(Kind::Invalid),
        SMALL,
    ));
    v.push(case(
        "stream: run cut off by the end of the attribute",
        nr(&[0x44, 0x01], 0, 1024, 1024, 1024),
        E(Kind::Truncated),
        SMALL,
    ));
    v.push(case(
        "stream: a run reaching past the volume",
        nr(&[0x41, 0x01, 0x00, 0x00, 0x00, 0x01], 0, 1024, 1024, 1024),
        E(Kind::Corrupt),
        SMALL,
    ));
    v.push(case(
        "stream: 2^40 sparse clusters, last VCN says one",
        nr(&sparse_run(1 << 40), 0, 1024, 1024, 1024),
        E(Kind::Corrupt),
        SMALL,
    ));
    // Huge but self-consistent: a sparse stream of 2^50 bytes from a 128 KiB source must read
    // zeros through a small buffer, not allocate its size.
    v.push(case(
        "stream: sparse stream of 2^50 bytes, consistent (reads zeros)",
        nr(&sparse_run(1 << 40), (1 << 40) - 1, 1 << 50, 1 << 50, 0),
        Fine,
        SMALL,
    ));
    // The same stream as the volume's own $MFT: every record read is zeros, so it is refused.
    v.push(case(
        "record 0: $MFT is 2^50 bytes of sparse zeros",
        with_record(
            0,
            &[common::nonresident(
                0x80,
                &sparse_run(1 << 40),
                (1 << 40) - 1,
                1 << 50,
                1 << 50,
                1 << 50,
            )],
        ),
        E(Kind::Invalid),
        SMALL,
    ));

    // Run lists decoded directly, with the caller's limits.
    let many: Vec<u8> = (0..200_000u32).flat_map(|_| [0x11u8, 0x01, 0x01]).collect();
    v.push(case(
        "runs: 200,000 runs against a cap of 65,536",
        Input::Runs {
            data: many.clone(),
            max_runs: 65_536,
            total_clusters: u64::MAX / 2,
        },
        E(Kind::Limit),
        (2 * MIB, 3 * MIB),
    ));
    v.push(case(
        "runs: 200,000 runs against a cap of 0",
        Input::Runs {
            data: many,
            max_runs: 0,
            total_clusters: u64::MAX / 2,
        },
        E(Kind::Limit),
        SMALL,
    ));
    v.push(case(
        "runs: length u64::MAX and an LCN, volume of 2^62 clusters",
        Input::Runs {
            data: vec![0x18, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01],
            max_runs: 65_536,
            total_clusters: 1 << 62,
        },
        E(Kind::Corrupt),
        SMALL,
    ));
    v.push(case(
        "runs: two LCN deltas of i64::MAX on a volume of u64::MAX clusters",
        Input::Runs {
            data: vec![
                0x81, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F, 0x81, 0x01, 0xFF, 0xFF,
                0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F, 0x00,
            ],
            max_runs: 65_536,
            total_clusters: u64::MAX,
        },
        E(Kind::Corrupt),
        SMALL,
    ));
    v.push(case(
        "runs: header with a zero length width",
        Input::Runs {
            data: vec![0x10, 0x00],
            max_runs: 65_536,
            total_clusters: 1 << 20,
        },
        E(Kind::Invalid),
        SMALL,
    ));

    // LZNT1: headers that declare far more than the input holds.
    let lz = |input: Vec<u8>, limit: usize| Input::Lznt1 { input, limit };
    v.push(case(
        "lznt1: compressed chunk of 4096 bytes, 3 bytes of input, limit usize::MAX",
        lz(vec![0xFF, 0xBF, 1, 2, 3], usize::MAX),
        E(Kind::Truncated),
        SMALL,
    ));
    v.push(case(
        "lznt1: uncompressed chunk of 4096 bytes, 3 bytes of input, limit usize::MAX",
        lz(vec![0xFF, 0x3F, 1, 2, 3], usize::MAX),
        E(Kind::Truncated),
        SMALL,
    ));
    v.push(case(
        "lznt1: header cut off",
        lz(vec![0xFF], usize::MAX),
        E(Kind::Truncated),
        SMALL,
    ));
    v.push(case(
        "lznt1: a full uncompressed chunk under a limit of 10",
        lz([&[0xFFu8, 0x3F][..], &[7u8; 4096]].concat(), 10),
        E(Kind::Limit),
        SMALL,
    ));
    v.push(case(
        "lznt1: 2,000 full chunks (8 MB) under a limit of 100,000",
        lz(
            (0..2000)
                .flat_map(|_| [&[0xFFu8, 0x3F][..], &[7u8; 4096]].concat())
                .collect(),
            100_000,
        ),
        E(Kind::Limit),
        (128 * KIB, 512 * KIB),
    ));
    v.push(case(
        "lznt1 unit: no input, unit size usize::MAX",
        Input::Unit {
            input: Vec::new(),
            size: usize::MAX,
        },
        E(Kind::Limit),
        SMALL,
    ));
    v.push(case(
        "lznt1 unit: no input, unit size 2^40",
        Input::Unit {
            input: Vec::new(),
            size: 1 << 40,
        },
        E(Kind::Limit),
        SMALL,
    ));
    v.push(case(
        "lznt1 unit: a 64 KiB unit (the largest real one) is accepted",
        Input::Unit {
            input: Vec::new(),
            size: 64 * 1024,
        },
        Fine,
        (128 * KIB, 256 * KIB),
    ));

    // Index structures: counts, offsets and lengths at 0xFFFFFFFF and friends.
    v.push(case(
        "index root: valid, 100 entries (control)",
        Input::Root(index_root_of(100)),
        Fine,
        SMALL,
    ));
    v.push(case(
        "index root: 9,000 entries against a cap of 8,192",
        Input::Root(index_root_of(MAX_ENTRIES_PER_NODE + 808)),
        E(Kind::Limit),
        SMALL,
    ));
    for (name, off, value, kind) in [
        ("total size 0xFFFFFFFF", 20, 0xFFFF_FFFFu32, Kind::Truncated),
        (
            "first entry offset 0xFFFFFFFF",
            16,
            0xFFFF_FFFF,
            Kind::Corrupt,
        ),
        ("first entry offset 0", 16, 0, Kind::Corrupt),
        (
            "total size 0x7FFFFFF0, allocated 0xFFFFFFFF",
            20,
            0x7FFF_FFF0,
            Kind::Truncated,
        ),
    ] {
        v.push(case(
            &format!("index root: {name}"),
            {
                let mut r = index_root_of(2);
                if off == 20 {
                    put32(&mut r, 24, 0xFFFF_FFFF);
                }
                put32(&mut r, off, value);
                Input::Root(r)
            },
            E(kind),
            SMALL,
        ));
    }
    for (name, off, bytes, kind) in [
        ("entry length 0xFFFF", 8, vec![0xFF, 0xFF], Kind::Corrupt),
        ("entry length 0", 8, vec![0, 0], Kind::Corrupt),
        ("entry length 8", 8, vec![8, 0], Kind::Corrupt),
        (
            "key length 0xFFFF on a non-last entry",
            10,
            vec![0xFF, 0xFF],
            Kind::Corrupt,
        ),
    ] {
        v.push(case(
            &format!("index root first entry: {name}"),
            {
                let mut r = index_root_of(2);
                r[32 + off..32 + off + bytes.len()].copy_from_slice(&bytes);
                Input::Root(r)
            },
            E(kind),
            SMALL,
        ));
    }
    v.push(case(
        "index record: valid (control)",
        Input::IndexRecord(index_record_with(|_| {})),
        Fine,
        SMALL,
    ));
    for (name, at, value, kind) in [
        (
            "total size 0xFFFFFFFF",
            28usize,
            0xFFFF_FFFFu32,
            Kind::Corrupt,
        ),
        (
            "first entry offset 0xFFFFFFFF",
            24,
            0xFFFF_FFFF,
            Kind::Corrupt,
        ),
    ] {
        v.push(case(
            &format!("index record: {name}"),
            Input::IndexRecord(index_record_with(|r| put32(r, at, value))),
            E(kind),
            SMALL,
        ));
    }
    // A declared allocation far past the buffer is only a bound on the total size, never read.
    v.push(case(
        "index root: allocated size 0xFFFFFFFF (a bound, not a length)",
        Input::Root({
            let mut r = index_root_of(2);
            put32(&mut r, 24, 0xFFFF_FFFF);
            r
        }),
        Fine,
        SMALL,
    ));
    v.push(case(
        "index record: allocated size 0xFFFFFFFF (a bound, not a length)",
        Input::IndexRecord(index_record_with(|r| put32(r, 32, 0xFFFF_FFFF))),
        Fine,
        SMALL,
    ));
    v.push(case(
        "index record: signature wrong",
        Input::IndexRecord(index_record_with(|r| r[..4].copy_from_slice(b"FILE"))),
        E(Kind::Invalid),
        SMALL,
    ));

    caps_on_lists_and_roots(&mut v);

    v
}

/// `count` list entries of the wanted stream (the unnamed `$DATA`), each naming another extension
/// record (100, 101, ...; none exists). The cap is checked from the list alone, before any record
/// is read, so only the count of distinct records naming the wanted stream matters.
fn many_extension_records(count: u64) -> Input {
    let mut value = Vec::new();
    for i in 0..count {
        value.extend(common::list_entry(
            0x80,
            2 + i,
            common::fileref(100 + i, 1),
            7,
            "",
        ));
    }
    let cfg = common::ListCfg {
        list_value: Some(value),
        ..common::ListCfg::default()
    };
    Input::StreamOf {
        img: common::list_image(&cfg),
        index: common::LIST_BASE,
    }
}

/// The crate caps on what a volume can make the reader hold: the list value, the distinct
/// extension records and the index root. Each has a control at the cap and a case one past it.
fn caps_on_lists_and_roots(v: &mut Vec<Case>) {
    use Expect::Err as E;
    let cap_list = volume::MAX_LIST_BYTES;
    let sparse_list = |bytes: u64| {
        let clusters = bytes / common::CLUSTER as u64;
        let attr = common::nonresident(
            0x20,
            &sparse_run(clusters),
            clusters - 1,
            bytes,
            bytes,
            bytes,
        );
        let mut img = common::image();
        let at = rec_at(4);
        img[at..at + 1024].copy_from_slice(&common::record(&[attr], true));
        Input::StreamOf { img, index: 4 }
    };
    // A zero-filled list of exactly the cap is read whole and then is not a list (`Corrupt`), so this
    // control only shows that the size check lets it through (the case is not named a control: the probe wants those to end Ok); one cluster more is `Limit`, refused
    // before any byte is read.
    v.push(case(
        "attribute list: value of MAX_LIST_BYTES (at the cap: passes the size check, then is not a list)",
        sparse_list(cap_list),
        E(Kind::Corrupt),
        (2 * MIB, 4 * MIB),
    ));
    v.push(case(
        "attribute list: value of MAX_LIST_BYTES + one cluster",
        sparse_list(cap_list + common::CLUSTER as u64),
        E(Kind::Limit),
        SMALL,
    ));
    v.push(case(
        "attribute list: 64 distinct extension records of the wanted stream (at the cap: the first is read and is not in the MFT)",
        many_extension_records(volume::MAX_EXTENSION_RECORDS as u64),
        E(Kind::Invalid),
        SMALL,
    ));
    v.push(case(
        "attribute list: 65 distinct extension records of the wanted stream",
        many_extension_records(volume::MAX_EXTENSION_RECORDS as u64 + 1),
        E(Kind::Limit),
        SMALL,
    ));
    let sparse_root = |bytes: u64| {
        let clusters = bytes.div_ceil(common::CLUSTER as u64);
        let attr = common::nonresident_named(
            0x90,
            "$I30",
            &sparse_run(clusters),
            clusters - 1,
            clusters * common::CLUSTER as u64,
            bytes,
            bytes,
        );
        let mut img = common::image();
        let at = rec_at(1);
        img[at..at + 1024].copy_from_slice(&common::dir_record(&[attr]));
        Input::DirOpen { img, index: 1 }
    };
    v.push(case(
        "index root: MAX_ROOT_SIZE bytes (at the cap: passes the size check, then is not a root)",
        sparse_root(dir::MAX_ROOT_SIZE),
        E(Kind::Corrupt),
        (2 * 64 * KIB, 4 * 64 * KIB),
    ));
    v.push(case(
        "index root: MAX_ROOT_SIZE + 1 bytes",
        sparse_root(dir::MAX_ROOT_SIZE + 1),
        E(Kind::Limit),
        SMALL,
    ));
}
