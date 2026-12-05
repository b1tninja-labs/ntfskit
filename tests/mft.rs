//! Tests for the `mft` rows of `ROADMAP.md`. Images are **derived** (see `tests/common`), not real.

mod common;
mod volimg;

use ntfskit::Error;
use ntfskit::attr::AttrType;
use ntfskit::record::FileReference;
use ntfskit::volume::{MirrorState, Volume};

#[test]
fn record_zero_describes_the_mft() {
    let img = common::image();
    let vol = Volume::open(&img[..]).unwrap();
    assert_eq!(vol.mft().size(), 8192);
    assert_eq!(vol.boot().mft_lcn(), 4);
    // The MFT stream's first bytes are record 0 itself.
    let mut sig = [0u8; 4];
    vol.mft().read_at(vol.source(), 0, &mut sig).unwrap();
    assert_eq!(&sig, b"FILE");
}

#[test]
fn record_n_is_found_through_the_runs() {
    let img = common::image();
    let vol = Volume::open(&img[..]).unwrap();
    let rec = vol.read_record(1).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    let mut buf = vec![0u8; 10];
    s.read_at(vol.source(), 0, &mut buf).unwrap();
    assert_eq!(&buf, b"hello hive");
}

#[test]
fn record_past_the_mft_is_refused() {
    let img = common::image();
    let vol = Volume::open(&img[..]).unwrap();
    assert!(vol.read_record(7).is_err()); // zeros: no "FILE" signature
    assert_eq!(
        vol.read_record(8).unwrap_err(),
        Error::Invalid("read past the end of the stream")
    );
    assert!(vol.read_record(u64::MAX).is_err());
}

#[test]
fn mirror_differs_is_reported_not_fatal() {
    // Identical copies of records 0 to 3.
    let img = volimg::mirror_image();
    let vol = Volume::open(&img[..]).unwrap();
    let report = vol.mirror_report();
    assert_eq!(report.states(), &vec![MirrorState::Same; 4][..]);
    assert!(!report.differs());

    // One byte of record 1's copy changed: only that record differs, and the volume still opens.
    let mut img = volimg::mirror_image();
    let at = volimg::MIRROR_LCN * common::CLUSTER + 1024;
    let text = img[at..at + 1024]
        .windows(10)
        .position(|w| w == b"hello hive")
        .unwrap();
    img[at + text + 9] = b'X';
    let vol = Volume::open(&img[..]).unwrap();
    let report = vol.mirror_report();
    assert!(report.differs());
    assert_eq!(
        report.states(),
        &[
            MirrorState::Same,
            MirrorState::Differs,
            MirrorState::Same,
            MirrorState::Same
        ]
    );
    // Reading through the volume is unaffected.
    assert!(vol.read_record(1).is_ok());

    // A mirror that is not there (zeros): reported per record, not an error.
    let mut img = volimg::mirror_image();
    let at = volimg::MIRROR_LCN * common::CLUSTER;
    img[at..at + 4096].fill(0);
    let vol = Volume::open(&img[..]).unwrap();
    let report = vol.mirror_report();
    // Unreadable is reported per record but is not a difference.
    assert!(!report.differs());
    assert!(
        report
            .states()
            .iter()
            .all(|s| matches!(s, MirrorState::MirrorUnreadable(_)))
    );

    // A mirror cluster past the end of the source is also only a finding.
    let mut img = volimg::mirror_image();
    img[56..64].copy_from_slice(&126u64.to_le_bytes());
    let vol = Volume::open(&img[..]).unwrap();
    let report = vol.mirror_report();
    assert!(!report.differs());
    assert!(
        report
            .states()
            .iter()
            .any(|s| matches!(s, MirrorState::MirrorUnreadable(_)))
    );

    // Unreadable records next to a real difference: still a difference.
    let mut img = volimg::mirror_image();
    let at = volimg::MIRROR_LCN * common::CLUSTER + 1024;
    let text = img[at..at + 1024]
        .windows(10)
        .position(|w| w == b"hello hive")
        .unwrap();
    img[at + text + 9] = b'X';
    img[at + 1024..at + 3072].fill(0);
    let report = Volume::open(&img[..]).unwrap().mirror_report();
    assert!(matches!(
        report.states(),
        [
            MirrorState::Same,
            MirrorState::Differs,
            MirrorState::MirrorUnreadable(_),
            MirrorState::MirrorUnreadable(_)
        ]
    ));
    assert!(report.differs());
}

#[test]
fn the_mirror_comparison_ignores_the_update_sequence_number() {
    // Rewrite the mirror's record 2 with another update sequence number (header array and both
    // block tails): the raw bytes differ, the fixed-up record is the same.
    let mut img = volimg::mirror_image();
    let at = volimg::MIRROR_LCN * common::CLUSTER + 2 * 1024;
    let usa = usize::from(u16::from_le_bytes([img[at + 4], img[at + 5]]));
    for place in [usa, 510, 1022] {
        img[at + place..at + place + 2].copy_from_slice(&0x0999u16.to_le_bytes());
    }
    let vol = Volume::open(&img[..]).unwrap();
    assert_eq!(
        vol.mirror_report().states(),
        &vec![MirrorState::Same; 4][..]
    );
}

#[test]
fn the_mirror_is_compared_only_as_far_as_the_mft_goes() {
    // The shared image's `$MFT` has eight records, so four are compared; the report never has more.
    let img = volimg::mirror_image();
    let vol = Volume::open(&img[..]).unwrap();
    assert_eq!(vol.mirror_report().states().len(), 4);
}

/// Both halves of "record 0 must describe the MFT", each by its exact error.
#[test]
fn record_zero_not_in_use_or_without_data_is_refused() {
    let at = common::MFT_LCN * common::CLUSTER;
    // Half one: the in-use flag (offset 22) cleared; fix-up tails are untouched by this edit.
    let mut img = common::image();
    img[at + 22] = 0;
    assert_eq!(
        Volume::open(&img[..]).unwrap_err(),
        Error::Corrupt("record 0 is not in use")
    );
    // Half two: record 0 in use but with no unnamed $DATA (only a resident $STANDARD_INFORMATION).
    let mut img = common::image();
    let bare = common::record(&[common::resident(0x10, "", &[0u8; 8])], true);
    img[at..at + 1024].copy_from_slice(&bare);
    assert_eq!(
        Volume::open(&img[..]).unwrap_err(),
        Error::Corrupt("record 0 has no data stream")
    );
}

const FREED: usize = 3;

fn freed_record_image() -> Vec<u8> {
    let mut img = common::image();
    img[common::MFT_LCN * common::CLUSTER + FREED * 1024 + 22] = 0;
    img
}

#[test]
fn a_record_that_is_not_in_use_is_refused() {
    // Control: the unmodified image serves record 3.
    let good = common::image();
    let vol = Volume::open(&good[..]).unwrap();
    assert!(vol.stream_of(3, AttrType::Data, "").unwrap().is_some());

    let img = freed_record_image();
    let vol = Volume::open(&img[..]).unwrap();
    assert_eq!(
        vol.stream_of(3, AttrType::Data, "").unwrap_err(),
        Error::Invalid("record not in use")
    );
    let record = vol.read_record(3).unwrap();
    assert!(!record.in_use());
    assert_eq!(
        vol.stream(&record, AttrType::Data, "").unwrap_err(),
        Error::Invalid("record not in use")
    );
    let reference = FileReference::new(3, 1).unwrap();
    assert_eq!(
        vol.stream_of_ref(reference, AttrType::Data, "")
            .unwrap_err(),
        Error::Invalid("record not in use")
    );
}

#[test]
fn an_extension_record_is_not_a_base_record() {
    let mut img = common::image();
    // Record 1 becomes an extension record of record 3 (base reference at offset 32).
    let at = common::MFT_LCN * common::CLUSTER + 1024;
    img[at + 32..at + 40].copy_from_slice(&common::fileref(3, 1).to_le_bytes());
    let vol = Volume::open(&img[..]).unwrap();
    assert_eq!(
        vol.stream_of(1, AttrType::Data, "").unwrap_err(),
        Error::Invalid("not a base record")
    );
    // The base record itself is still served.
    assert!(vol.stream_of(3, AttrType::Data, "").unwrap().is_some());
}

#[test]
fn a_reference_is_checked_against_the_record() {
    let img = common::image();
    let vol = Volume::open(&img[..]).unwrap();
    // The image's records carry sequence 1.
    let good = FileReference::new(3, 1).unwrap();
    let stream = vol
        .stream_of_ref(good, AttrType::Data, "")
        .unwrap()
        .unwrap();
    let mut buf = [0u8; 4];
    stream.read_at(vol.source(), 0, &mut buf).unwrap();
    assert_eq!(&buf, b"main");
    let stale = FileReference::new(3, 2).unwrap();
    assert_eq!(
        vol.stream_of_ref(stale, AttrType::Data, "").unwrap_err(),
        Error::Invalid("stale file reference")
    );
}
