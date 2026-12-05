//! Tests for `ntfskit::runs` (row `ntfs.attr.runs`).
//!
//! Every vector is hand-built from the layout in `docs/sources.md` ("Data runs"); none was taken
//! from a real volume, so a pass proves agreement with the secondary documents only.

use ntfskit::Error;
use ntfskit::runs::{Limits, Run, check_allocation, decode, lookup, total_clusters};

const LIM: Limits = Limits {
    max_runs: 16,
    total_clusters: 0x1_0000,
};

#[test]
fn flatcap_example_decodes() {
    let runs = decode(&[0x21, 0x18, 0x34, 0x56, 0x00], 0, LIM).unwrap();
    assert_eq!(
        runs,
        [Run {
            vcn: 0,
            length: 0x18,
            lcn: Some(0x5634)
        }]
    );
    // A nonzero first VCN offsets only the VCN.
    let runs = decode(&[0x21, 0x18, 0x34, 0x56, 0x00], 7, LIM).unwrap();
    assert_eq!(runs[0].vcn, 7);
    assert_eq!(runs[0].lcn, Some(0x5634));
}

#[test]
fn negative_offset_moves_backwards() {
    // 4 clusters at 0x100; 2 at 0x100 + (-16) = 0xF0 (offset F0 FF); 1 at 0xF0 + 0x20 = 0x110.
    let data = [
        0x21, 0x04, 0x00, 0x01, 0x21, 0x02, 0xF0, 0xFF, 0x11, 0x01, 0x20, 0x00,
    ];
    let runs = decode(&data, 0, LIM).unwrap();
    assert_eq!(runs[0].lcn, Some(0x100));
    assert_eq!(runs[1].lcn, Some(0xF0));
    assert_eq!(runs[2].lcn, Some(0x110));
    assert_eq!(runs[2].vcn, 6);
    // A first run with a negative offset goes below 0 and is refused.
    assert!(matches!(
        decode(&[0x11, 0x01, 0xFF, 0x00], 0, LIM),
        Err(Error::Corrupt(_))
    ));
}

#[test]
fn sparse_run_has_no_lcn() {
    // 4 clusters at 0x10, 8 sparse, 2 more at 0x10 + 5 (relative to the last real run).
    let data = [0x11, 0x04, 0x10, 0x01, 0x08, 0x11, 0x02, 0x05, 0x00];
    let runs = decode(&data, 0, LIM).unwrap();
    assert_eq!(runs[1].lcn, None);
    assert_eq!(runs[1].length, 8);
    assert_eq!(runs[2].lcn, Some(0x15));
    assert_eq!(runs[2].vcn, 12);
    assert_eq!(lookup(&runs, 6), Some((None, 6)));
    assert_eq!(lookup(&runs, 2), Some((Some(0x12), 2)));
    assert_eq!(lookup(&runs, 12), Some((Some(0x15), 2)));
    assert_eq!(lookup(&runs, 14), None);
    assert_eq!(total_clusters(&runs), Some(14));
    assert_eq!(check_allocation(&runs, 14), Ok(()));
    assert!(check_allocation(&runs, 15).is_err());
    // A sparse first run is fine.
    let runs = decode(&[0x01, 0x03, 0x00], 0, LIM).unwrap();
    assert_eq!(runs[0].lcn, None);
}

#[test]
fn terminator_and_overrun() {
    // The terminator stops the walk; trailing bytes are ignored.
    let runs = decode(&[0x11, 0x01, 0x02, 0x00, 0x11, 0x09, 0x09], 0, LIM).unwrap();
    assert_eq!(runs.len(), 1);
    // Empty list, and a list that ends at a run boundary without a terminator, are accepted.
    assert_eq!(decode(&[], 0, LIM), Ok(vec![]));
    assert_eq!(decode(&[0x00], 0, LIM), Ok(vec![]));
    assert_eq!(decode(&[0x11, 0x01, 0x02], 0, LIM).unwrap().len(), 1);
    // Cut inside a run is truncated.
    assert_eq!(decode(&[0x11, 0x01], 0, LIM), Err(Error::Truncated));
    assert_eq!(decode(&[0x21, 0x01], 0, LIM), Err(Error::Truncated));
    // Widths over 8, zero length width and zero length are refused.
    let wide = [0x09u8, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0];
    assert!(matches!(decode(&wide, 0, LIM), Err(Error::Invalid(_))));
    let wide_off = [0x91u8, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0];
    assert!(matches!(decode(&wide_off, 0, LIM), Err(Error::Invalid(_))));
    assert!(matches!(
        decode(&[0x10, 0x05, 0], 0, LIM),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        decode(&[0x11, 0x00, 0x05, 0], 0, LIM),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn lcn_overflow_is_refused() {
    let big = Limits {
        max_runs: 4,
        total_clusters: u64::MAX,
    };
    // 8-byte offset i64::MAX, then +1: the running LCN overflows.
    let mut data = vec![0x81, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];
    data.extend_from_slice(&[0x11, 0x01, 0x01, 0x00]);
    assert!(matches!(decode(&data, 0, big), Err(Error::Corrupt(_))));
    // A sign-extended 8-byte negative offset (-16) is a valid delta: 0x10 - 16 = 0.
    let neg = [
        0x81, 0x01, 0x10, 0, 0, 0, 0, 0, 0, 0, 0x81, 0x01, 0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF, 0x00,
    ];
    assert_eq!(decode(&neg, 0, big).unwrap()[1].lcn, Some(0));
    // LCN at or past the volume, and a run that ends past it.
    let small = Limits {
        max_runs: 4,
        total_clusters: 0x20,
    };
    assert!(matches!(
        decode(&[0x11, 0x01, 0x20, 0x00], 0, small),
        Err(Error::Corrupt(_))
    ));
    assert!(matches!(
        decode(&[0x11, 0x02, 0x1F, 0x00], 0, small),
        Err(Error::Corrupt(_))
    ));
    assert!(decode(&[0x11, 0x01, 0x1F, 0x00], 0, small).is_ok());
    // A length so large that LCN + length overflows u64.
    let mut huge = vec![0x18, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    huge.push(0x00);
    huge.insert(9, 0x05);
    assert!(matches!(decode(&huge, 0, big), Err(Error::Corrupt(_))));
    // VCN accumulation overflow (sparse run of u64::MAX, then one more cluster).
    let mut v = vec![0x08];
    v.extend_from_slice(&[0xFF; 8]);
    v.extend_from_slice(&[0x01, 0x01, 0x00]);
    assert!(matches!(decode(&v, 0, big), Err(Error::Corrupt(_))));
}

#[test]
fn runs_past_the_attribute_are_refused() {
    // Header promises 4 length + 4 offset bytes but only 3 follow.
    assert_eq!(
        decode(&[0x44, 0x01, 0x02, 0x03], 0, LIM),
        Err(Error::Truncated)
    );
    // The run count is capped.
    let two = Limits {
        max_runs: 2,
        total_clusters: 0x1_0000,
    };
    let data = [0x11, 0x01, 0x01, 0x11, 0x01, 0x01, 0x11, 0x01, 0x01, 0x00];
    assert!(matches!(decode(&data, 0, two), Err(Error::Limit(_))));
    assert_eq!(decode(&data[..6], 0, two).unwrap().len(), 2);
    let zero = Limits {
        max_runs: 0,
        total_clusters: 1,
    };
    assert!(matches!(
        decode(&[0x11, 0x01, 0x00, 0x00], 0, zero),
        Err(Error::Limit(_))
    ));
}

#[test]
fn lookup_edges() {
    let runs = decode(&[0x11, 0x04, 0x10, 0x11, 0x02, 0x20, 0x00], 10, LIM).unwrap();
    assert_eq!(lookup(&runs, 9), None);
    assert_eq!(lookup(&runs, 10), Some((Some(0x10), 4)));
    assert_eq!(lookup(&runs, 13), Some((Some(0x13), 1)));
    assert_eq!(lookup(&runs, 14), Some((Some(0x30), 2)));
    assert_eq!(lookup(&runs, 16), None);
    assert_eq!(lookup(&[], 0), None);
}
