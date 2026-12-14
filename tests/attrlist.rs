//! Tests for the `attrlist` rows of `ROADMAP.md`.
//!
//! Every vector is **derived** from the layouts in `docs/sources.md` (`$ATTRIBUTE_LIST` and the
//! attribute header), not read from a real volume: a pass shows the code follows those documents.
//! The split-stream image is built in `tests/common` (`list_image`).

mod common;

use common::{
    BASE_EXTENT_ID, EXT_EXTENT_ID, LIST_BASE, LIST_EXT, LIST_STREAM_SIZE, ListCfg, fileref,
    list_entry,
};
use ntfskit::Error;
use ntfskit::attr::AttrType;
use ntfskit::attrlist::{self, MAX_ENTRIES};
use ntfskit::volume::{MAX_EXTENSION_RECORDS, Volume};

/// The error of reading the split stream of an image built from `cfg`.
fn error_of(cfg: &ListCfg) -> Error {
    let img = common::list_image(cfg);
    let vol = Volume::open(&img[..]).unwrap();
    vol.stream_of(LIST_BASE, AttrType::Data, "").unwrap_err()
}

fn read_all(img: &[u8]) -> Vec<u8> {
    let vol = Volume::open(img).unwrap();
    let s = vol
        .stream_of(LIST_BASE, AttrType::Data, "")
        .unwrap()
        .unwrap();
    assert_eq!(s.size(), LIST_STREAM_SIZE as u64);
    let mut b = vec![0u8; LIST_STREAM_SIZE];
    s.read_at(vol.source(), 0, &mut b).unwrap();
    b
}

// ---- following the list ---------------------------------------------------------------------

#[test]
fn extension_record_is_followed() {
    let img = common::list_image(&ListCfg::default());
    assert_eq!(read_all(&img), common::expected_list_stream(&img));
}

#[test]
fn bytes_are_read_across_the_extent_boundary() {
    let img = common::list_image(&ListCfg::default());
    let vol = Volume::open(&img[..]).unwrap();
    let s = vol
        .stream_of(LIST_BASE, AttrType::Data, "")
        .unwrap()
        .unwrap();
    // The first extent ends at byte 2,048 (cluster 25); the second starts at cluster 30.
    let mut b = [0u8; 20];
    s.read_at(vol.source(), 2038, &mut b).unwrap();
    let want = common::expected_list_stream(&img);
    assert_eq!(b[..], want[2038..2058]);
    assert_eq!(
        b[..10],
        img[25 * common::CLUSTER + 1014..26 * common::CLUSTER]
    );
    assert_eq!(
        b[10..],
        img[30 * common::CLUSTER..30 * common::CLUSTER + 10]
    );
}

#[test]
fn a_non_resident_list_is_read_through_its_runs() {
    let cfg = ListCfg {
        list_nonresident: true,
        ..ListCfg::default()
    };
    let img = common::list_image(&cfg);
    assert_eq!(read_all(&img), common::expected_list_stream(&img));
}

#[test]
fn an_extension_records_own_list_is_not_followed() {
    // The extension record's list names the base and itself; it is ignored, so nothing loops.
    let cfg = ListCfg {
        ext_own_list: true,
        ..ListCfg::default()
    };
    let img = common::list_image(&cfg);
    assert_eq!(read_all(&img), common::expected_list_stream(&img));
}

#[test]
fn the_list_itself_can_be_asked_for() {
    let cfg = ListCfg::default();
    let img = common::list_image(&cfg);
    let vol = Volume::open(&img[..]).unwrap();
    let s = vol
        .stream_of(LIST_BASE, AttrType::AttributeList, "")
        .unwrap()
        .unwrap();
    assert_eq!(s.size(), cfg.value().len() as u64);
}

#[test]
fn another_type_or_name_finds_nothing() {
    let img = common::list_image(&ListCfg::default());
    let vol = Volume::open(&img[..]).unwrap();
    assert!(
        vol.stream_of(LIST_BASE, AttrType::Data, "nope")
            .unwrap()
            .is_none()
    );
    assert!(
        vol.stream_of(LIST_BASE, AttrType::Bitmap, "")
            .unwrap()
            .is_none()
    );
}

#[test]
fn records_without_a_list_work_through_stream_of() {
    let img = common::image();
    let vol = Volume::open(&img[..]).unwrap();
    let s = vol.stream_of(3, AttrType::Data, "ads").unwrap().unwrap();
    assert_eq!(s.size(), 3);
}

#[test]
fn stream_still_refuses_a_record_with_a_list() {
    let img = common::list_image(&ListCfg::default());
    let vol = Volume::open(&img[..]).unwrap();
    let rec = vol.read_record(LIST_BASE).unwrap();
    assert!(matches!(
        vol.stream(&rec, AttrType::Data, ""),
        Err(Error::Unsupported(_))
    ));
}

// ---- refusals -------------------------------------------------------------------------------

#[test]
fn base_reference_mismatch_is_corrupt() {
    let cfg = ListCfg {
        ext_base: fileref(3, 1),
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&cfg),
        Error::Corrupt("extension record names another base record")
    );
}

#[test]
fn an_extension_record_that_is_not_in_use_is_corrupt() {
    let cfg = ListCfg {
        ext_in_use: false,
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&cfg),
        Error::Corrupt("extension record is not in use")
    );
}

/// The loops an extension record's base reference can form: the base reference is compared with
/// the record the list was read from, so a record that is its own base, or two records that are
/// each other's base, never reach the base record and are refused (they cannot be followed round).
#[test]
fn list_loop_is_refused() {
    // Record 5 claims to be its own base: the base record 4 is never reached.
    let own = ListCfg {
        ext_base: fileref(LIST_EXT, 1),
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&own),
        Error::Corrupt("extension record names another base record")
    );
    // Records 5 and 6 name each other as base; the list names record 5.
    let ring = ListCfg {
        ext_base: fileref(6, 1),
        extra: vec![(6, common::record_ext(&[], true, 1, fileref(LIST_EXT, 1)))],
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&ring),
        Error::Corrupt("extension record names another base record")
    );
}

/// Not a loop: a list entry that names the base record as the holder of an attribute (type 0x80,
/// id 7) that the base record does not hold. The holder is looked up by type, name and id, and it
/// is missing.
#[test]
fn an_entry_naming_the_base_for_an_attribute_it_lacks_is_refused() {
    let mut v = list_entry(0x80, 0, fileref(LIST_BASE, 1), BASE_EXTENT_ID, "");
    v.extend(list_entry(
        0x80,
        2,
        fileref(LIST_BASE, 1),
        EXT_EXTENT_ID,
        "",
    ));
    let selfref = ListCfg {
        list_value: Some(v),
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&selfref),
        Error::Corrupt("list entry names an attribute that is not in its record")
    );
}

#[test]
fn a_list_naming_many_records_terminates() {
    // Every entry names the base record: the same record many times is read zero times, and the
    // walk ends at the cap instead of looping.
    let mut v = Vec::new();
    for _ in 0..MAX_ENTRIES {
        v.extend(list_entry(0x30, 0, fileref(LIST_BASE, 1), 1, ""));
    }
    v.extend(list_entry(0x30, 0, fileref(LIST_BASE, 1), 1, ""));
    let cfg = ListCfg {
        list_value: Some(v),
        ..ListCfg::default()
    };
    assert_eq!(error_of(&cfg), Error::Limit("attribute list entries"));
}

#[test]
fn entry_length_overrun_is_refused() {
    // Through the walk: the second entry claims 0x100 bytes of a 64-byte value.
    let mut v = list_entry(0x80, 0, fileref(LIST_BASE, 1), 2, "");
    v.extend(list_entry(0x80, 2, fileref(LIST_EXT, 1), 7, ""));
    v[32 + 4] = 0x00;
    v[32 + 5] = 0x01;
    let mut it = attrlist::walk(&v);
    assert!(it.next().unwrap().is_ok());
    assert_eq!(
        it.next().unwrap().unwrap_err(),
        Error::Corrupt("attribute list entry runs past the value")
    );
    assert!(it.next().is_none());
    // And through the volume.
    let cfg = ListCfg {
        list_value: Some(v),
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&cfg),
        Error::Corrupt("attribute list entry runs past the value")
    );
}

fn first(v: &[u8]) -> Result<attrlist::ListEntry<'_>, Error> {
    attrlist::walk(v).next().unwrap()
}

#[test]
fn entry_framing_rules_are_enforced() {
    let good = list_entry(0x80, 0, 5, 1, "ads");
    assert!(first(&good).is_ok());

    let mut short = good.clone();
    short[4] = 16; // shorter than the 26-byte header
    assert_eq!(
        first(&short).unwrap_err(),
        Error::Corrupt("attribute list entry shorter than its header")
    );
    let mut odd = good.clone();
    odd[4] = 30; // not a multiple of 8
    assert_eq!(
        first(&odd).unwrap_err(),
        Error::Corrupt("attribute list entry length not a multiple of 8")
    );
    let mut zero = good.clone();
    zero[4] = 0;
    assert!(first(&zero).is_err());
    let mut name_past = good.clone();
    name_past[6] = 40; // 80 name bytes in a 32-byte entry
    assert_eq!(
        first(&name_past).unwrap_err(),
        Error::Corrupt("attribute list name past the entry")
    );
    let mut name_in_header = good.clone();
    name_in_header[7] = 24;
    assert_eq!(
        first(&name_in_header).unwrap_err(),
        Error::Corrupt("attribute list name inside the header")
    );
    // Leftover bytes that cannot hold an entry.
    let mut tail = good;
    tail.extend([0u8; 8]);
    let mut it = attrlist::walk(&tail);
    assert!(it.next().unwrap().is_ok());
    assert!(it.next().unwrap().is_err());
    assert!(it.next().is_none());
}

#[test]
fn entry_fields_are_read() {
    let mut v = list_entry(0x80, 0, fileref(9, 3), 4, "");
    v.extend(list_entry(0x80, 7, 5, 2, "ads"));
    let got: Vec<_> = attrlist::walk(&v).collect::<Result<_, _>>().unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].attr_type(), AttrType::Data);
    assert_eq!(got[0].reference().index(), 9);
    assert_eq!(got[0].reference().sequence(), 3);
    assert_eq!(got[0].id(), 4);
    assert!(got[0].name().is_empty());
    assert_eq!((got[1].starting_vcn(), got[1].id()), (7, 2));
    assert_eq!(got[1].name().to_string_lossy(), "ads");
    assert_eq!(got[1].length(), 32);
}

#[test]
fn too_many_entries_are_refused() {
    let mut v = Vec::new();
    for _ in 0..=MAX_ENTRIES {
        v.extend(list_entry(0x30, 0, 5, 1, ""));
    }
    let results: Vec<_> = attrlist::walk(&v).collect();
    assert_eq!(results.len(), MAX_ENTRIES + 1);
    assert!(results[..MAX_ENTRIES].iter().all(Result::is_ok));
    assert_eq!(
        *results.last().unwrap(),
        Err(Error::Limit("attribute list entries"))
    );
}

#[test]
fn too_many_extension_records_are_refused() {
    // 65 distinct extension records: refused from the list alone, before any is read (records
    // 100 and up do not exist in the image).
    let mut v = list_entry(0x80, 0, fileref(LIST_BASE, 1), BASE_EXTENT_ID, "");
    for i in 0..=MAX_EXTENSION_RECORDS as u64 {
        v.extend(list_entry(0x80, 2, fileref(100 + i, 1), 7, ""));
    }
    let cfg = ListCfg {
        list_value: Some(v),
        ..ListCfg::default()
    };
    assert_eq!(error_of(&cfg), Error::Limit("extension records"));

    // Exactly the cap is not refused by the cap: the failure is the missing record instead.
    let mut v = list_entry(0x80, 0, fileref(LIST_BASE, 1), BASE_EXTENT_ID, "");
    for i in 0..MAX_EXTENSION_RECORDS as u64 {
        v.extend(list_entry(0x80, 2, fileref(100 + i, 1), 7, ""));
    }
    let cfg = ListCfg {
        list_value: Some(v),
        ..ListCfg::default()
    };
    assert_ne!(error_of(&cfg), Error::Limit("extension records"));
}

#[test]
fn records_of_other_streams_do_not_count_against_the_cap() {
    // The wanted stream (unnamed $DATA) lives in the base record and one extension record; the
    // list also names 70 distinct records (none exists) for a named stream and for another type.
    // Only the records holding the requested stream count, so the request is served.
    let mut v = ListCfg::default().value();
    for i in 0..70u64 {
        v.extend(list_entry(0x80, 0, fileref(100 + i, 1), 9, "other"));
        v.extend(list_entry(0x30, 0, fileref(200 + i, 1), 3, ""));
    }
    let cfg = ListCfg {
        list_value: Some(v),
        ..ListCfg::default()
    };
    let img = common::list_image(&cfg);
    let vol = Volume::open(&img[..]).unwrap();
    let s = vol
        .stream_of(LIST_BASE, AttrType::Data, "")
        .unwrap()
        .unwrap();
    assert_eq!(s.size(), LIST_STREAM_SIZE as u64);
    // Asking for the named stream does hit the cap: 70 records name it.
    assert_eq!(
        vol.stream_of(LIST_BASE, AttrType::Data, "other")
            .unwrap_err(),
        Error::Limit("extension records")
    );
}

#[test]
fn a_stale_sequence_is_refused() {
    let cfg = ListCfg {
        ext_ref_seq: 2,
        ..ListCfg::default()
    };
    assert_eq!(error_of(&cfg), Error::Invalid("stale file reference"));
    // The base record's own entry is checked too.
    let mut v = list_entry(0x80, 0, fileref(LIST_BASE, 9), BASE_EXTENT_ID, "");
    v.extend(list_entry(0x80, 2, fileref(LIST_EXT, 1), EXT_EXTENT_ID, ""));
    let cfg = ListCfg {
        list_value: Some(v),
        ..ListCfg::default()
    };
    assert_eq!(error_of(&cfg), Error::Invalid("stale file reference"));
}

#[test]
fn non_contiguous_vcns_are_refused() {
    // The second extent starts at VCN 3: cluster 2 has no extent.
    let cfg = ListCfg {
        ext_vcns: (3, 5),
        ..ListCfg::default()
    };
    assert_eq!(error_of(&cfg), Error::Corrupt("extents are not contiguous"));
    // An overlap: the second extent starts at VCN 1.
    let cfg = ListCfg {
        ext_vcns: (1, 4),
        ..ListCfg::default()
    };
    assert_eq!(error_of(&cfg), Error::Corrupt("extents are not contiguous"));
}

#[test]
fn the_list_must_agree_with_the_attribute_it_names() {
    // The entry's starting VCN differs from the extent's first VCN.
    let cfg = ListCfg {
        entry_vcn: Some(3),
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&cfg),
        Error::Corrupt("list entry starting VCN differs from the attribute")
    );
    // The entry's attribute id is not the extent's.
    let cfg = ListCfg {
        entry_ext_id: 99,
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&cfg),
        Error::Corrupt("list entry names an attribute that is not in its record")
    );
}

#[test]
fn a_stream_without_an_extent_at_vcn_zero_is_corrupt() {
    // Only the entry for the second extent is listed.
    let cfg = ListCfg {
        list_value: Some(list_entry(0x80, 2, fileref(LIST_EXT, 1), EXT_EXTENT_ID, "")),
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&cfg),
        Error::Corrupt("stream has no extent starting at VCN 0")
    );
}

#[test]
fn extents_listed_out_of_order_are_put_in_vcn_order() {
    let mut v = list_entry(0x80, 2, fileref(LIST_EXT, 1), EXT_EXTENT_ID, "");
    v.extend(list_entry(
        0x80,
        0,
        fileref(LIST_BASE, 1),
        BASE_EXTENT_ID,
        "",
    ));
    let cfg = ListCfg {
        list_value: Some(v),
        ..ListCfg::default()
    };
    let img = common::list_image(&cfg);
    assert_eq!(read_all(&img), common::expected_list_stream(&img));
}

#[test]
fn sizes_come_from_the_first_extent_and_must_fit_the_runs() {
    // Shrink the second extent to one cluster (VCN 2 only): the five-cluster size no longer fits
    // the three clusters of runs.
    let cfg = ListCfg {
        ext_vcns: (2, 2),
        ..ListCfg::default()
    };
    assert_eq!(
        error_of(&cfg),
        Error::Corrupt("stream larger than its runs")
    );
}

// ---- names that are not valid UTF-16 --------------------------------------------------------

/// Two names that differ only in their unpaired surrogate, and the replacement character a lossy
/// conversion would turn either into.
const LONE_HIGH: [u16; 2] = [0x61, 0xD800];
const LONE_LOW: [u16; 2] = [0x61, 0xDC00];
const REPLACED: [u16; 2] = [0x61, 0xFFFD];

fn content(vol: &Volume<&[u8]>, index: u64, name: &[u16]) -> Option<Vec<u8>> {
    let s = vol.stream_of_units(index, AttrType::Data, name).unwrap()?;
    let mut b = vec![0u8; usize::try_from(s.size()).unwrap()];
    s.read_at(vol.source(), 0, &mut b).unwrap();
    Some(b)
}

#[test]
fn a_stream_with_an_unpaired_surrogate_in_its_name_is_opened_by_units() {
    let mut img = common::image();
    let rec = common::record(
        &[
            common::resident(0x80, "", b"main"),
            common::resident_units(0x80, &LONE_HIGH, b"high"),
            common::resident_units(0x80, &LONE_LOW, b"low"),
        ],
        true,
    );
    let at = common::MFT_LCN * common::CLUSTER + 3 * 1024;
    img[at..at + 1024].copy_from_slice(&rec);
    let vol = Volume::open(&img[..]).unwrap();
    assert_eq!(content(&vol, 3, &LONE_HIGH).unwrap(), b"high");
    assert_eq!(content(&vol, 3, &LONE_LOW).unwrap(), b"low");
    assert_eq!(content(&vol, 3, &[]).unwrap(), b"main");
    assert_eq!(content(&vol, 3, &REPLACED), None);
    assert_eq!(content(&vol, 3, &[0x61]), None);
}

#[test]
fn a_listed_stream_with_an_unpaired_surrogate_in_its_name_is_opened_by_units() {
    let base = fileref(LIST_BASE, 1);
    let ext = fileref(LIST_EXT, 1);
    let mut list = list_entry(0x80, 0, base, BASE_EXTENT_ID, "");
    list.extend(common::list_entry_units(0x80, 0, ext, 1, &LONE_HIGH));
    let cfg = ListCfg {
        list_value: Some(list),
        extra: vec![(
            5,
            common::record_ext(
                &[common::resident_units(0x80, &LONE_HIGH, b"spilled")],
                true,
                1,
                base,
            ),
        )],
        ..ListCfg::default()
    };
    let img = common::list_image(&cfg);
    let vol = Volume::open(&img[..]).unwrap();
    assert_eq!(content(&vol, LIST_BASE, &LONE_HIGH).unwrap(), b"spilled");
    assert_eq!(content(&vol, LIST_BASE, &LONE_LOW), None);
    assert_eq!(content(&vol, LIST_BASE, &REPLACED), None);
}
