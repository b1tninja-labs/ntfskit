//! Tests for the `read` rows of `ROADMAP.md`. Images are **derived** (see `tests/common`), not real.

mod common;

use ntfskit::attr::AttrType;
use ntfskit::volume::Volume;

fn volume(img: &[u8]) -> Volume<&[u8]> {
    Volume::open(img).unwrap()
}

#[test]
fn resident_stream_reads() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(3).unwrap();
    let main = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    let ads = vol.stream(&rec, AttrType::Data, "ads").unwrap().unwrap();
    assert_eq!((main.size(), ads.size()), (4, 3));
    let mut b = [0u8; 2];
    main.read_at(vol.source(), 1, &mut b).unwrap();
    assert_eq!(&b, b"ai");
    let mut c = [0u8; 3];
    ads.read_at(vol.source(), 0, &mut c).unwrap();
    assert_eq!(&c, b"alt");
    assert!(vol.stream(&rec, AttrType::Data, "nope").unwrap().is_none());
}

#[test]
fn nonresident_stream_reads_through_runs() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(2).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    assert_eq!(s.size(), 4096);
    // A read straddling the end of cluster 1 (data) and the start of cluster 2 (sparse).
    let mut b = vec![0u8; 100];
    s.read_at(vol.source(), 1990, &mut b).unwrap();
    let want = common::expected_stream_two(&img);
    assert_eq!(b[..], want[1990..2090]);
    assert!(b[58..].iter().all(|&x| x == 0));
}

#[test]
fn sparse_and_uninitialized_read_as_zero() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(2).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    let mut all = vec![0xAAu8; 4096];
    s.read_at(vol.source(), 0, &mut all).unwrap();
    assert_eq!(all, common::expected_stream_two(&img));
    // The tail of the last cluster lies past the initialized size (3,500) yet its disk bytes are
    // non-zero, so zeros here prove the initialized size is honoured.
    assert_ne!(img[20 * common::CLUSTER + 600], 0);
    assert!(all[3500..].iter().all(|&x| x == 0));
}

#[test]
fn read_past_end_is_an_error() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(2).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    let mut b = [0u8; 2];
    let past = ntfskit::Error::Invalid("read past the end of the stream");
    assert_eq!(s.read_at(vol.source(), 4095, &mut b), Err(past));
    assert!(s.read_at(vol.source(), u64::MAX, &mut b).is_err());
    let mut empty = [0u8; 0];
    assert!(s.read_at(vol.source(), 4096, &mut empty).is_ok());
}

#[test]
#[ignore = "ntfs.read.stream: not built (M3): an extent planner is not built; read_at fills the caller's buffer"]
fn huge_hole_is_one_extent() {}

/// Patch an 8-byte field of record 2's `$DATA` attribute (derived image; offsets from the
/// non-resident header in `docs/sources.md`) and return the volume's error for reading it.
fn open_stream_error(field: usize, value: u64) -> ntfskit::Error {
    open_stream_error_with(&[(field, value)])
}

fn open_stream_error_with(patches: &[(usize, u64)]) -> ntfskit::Error {
    let mut img = common::image();
    for &(field, value) in patches {
        let at = common::MFT_LCN * common::CLUSTER + 2 * 1024 + 0x38 + field;
        img[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    let vol = Volume::open(&img[..]).unwrap();
    let rec = vol.read_record(2).unwrap();
    vol.stream(&rec, AttrType::Data, "").unwrap_err()
}

#[test]
fn runs_that_do_not_match_the_allocation_are_corrupt() {
    // last VCN 4 claims five clusters; the runs cover four. Allocated stays 4,096.
    assert!(matches!(
        open_stream_error(24, 4),
        ntfskit::Error::Corrupt(_)
    ));
}

#[test]
fn a_stream_larger_than_its_runs_is_corrupt() {
    // Real size 100,000 against four clusters (4,096 bytes).
    assert!(matches!(
        open_stream_error(48, 100_000),
        ntfskit::Error::Corrupt(_) | ntfskit::Error::Invalid(_)
    ));
}

#[test]
fn a_continuation_extent_is_unsupported() {
    assert_eq!(
        open_stream_error(16, 1),
        ntfskit::Error::Unsupported("continuation extent")
    );
}

#[test]
fn runs_shorter_than_the_declared_vcn_range_are_corrupt() {
    // Last VCN 4 (five clusters) with allocated 5,120, so the attribute's own size checks pass and
    // only the run total (four clusters) disagrees.
    assert_eq!(
        open_stream_error_with(&[(24, 4), (40, 5120)]),
        ntfskit::Error::Corrupt("data runs do not sum to the allocation")
    );
}

#[test]
fn sizes_beyond_the_runs_are_corrupt() {
    // Allocated, real and initialized all 100,000 against four clusters of runs and last VCN 3.
    assert_eq!(
        open_stream_error_with(&[(40, 100_000), (48, 100_000), (56, 100_000)]),
        ntfskit::Error::Corrupt("stream larger than its runs")
    );
}
