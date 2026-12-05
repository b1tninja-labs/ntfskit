//! Tests for the `mft` rows of `ROADMAP.md`. Images are **derived** (see `tests/common`), not real.

mod common;

use ntfskit::attr::AttrType;
use ntfskit::volume::Volume;
use ntfskit::{ByteSource, Error};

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
#[ignore = "ntfs.mft.bootstrap: not built (M3): the mirror comparison"]
fn mirror_differs_is_reported_not_fatal() {}

#[test]
fn record_zero_not_in_use_or_without_data_is_refused() {
    let mut img = common::image();
    let at = common::MFT_LCN * common::CLUSTER;
    // Flip record 0's in-use flag (offset 22) off: fix-up tails are untouched by this edit.
    img[at + 22] = 0;
    assert!(Volume::open(&img[..]).is_err());
    let _ = ByteSource::len(&img[..]);
}
