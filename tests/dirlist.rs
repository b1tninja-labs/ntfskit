//! Directories whose record carries an `$ATTRIBUTE_LIST` (found by the real-volume sweep: seven
//! directories of one Windows volume, among them the ones that hold most of the files, were
//! refused with `Unsupported` because `Directory::open` read only the base record).
//!
//! Derived, not real: the images are `dir_image` with the directory record rewritten by hand.

mod common;

use common::{
    BRANCH_DIR, BRANCH_NAMES, CLUSTER, MFT_LCN, SMALL_DIR, SMALL_NAMES, dir_record,
    entry_reference, file_name_key, fileref, index_entry, index_root_value, list_entry,
    nonresident_named, record_ext, resident,
};
use ntfskit::dir::{DirEntry, Directory};
use ntfskit::volume::Volume;

fn put_record(img: &mut [u8], index: usize, raw: &[u8]) {
    let at = MFT_LCN * CLUSTER + index * 1024;
    img[at..at + 1024].copy_from_slice(raw);
}

fn names(list: &[DirEntry]) -> Vec<String> {
    list.iter()
        .map(|e| e.file_name().unwrap().name.to_string_lossy())
        .collect()
}

fn entry(dir: u64, name: &str, sub: Option<u64>) -> Vec<u8> {
    index_entry(
        entry_reference(dir, name),
        Some(&file_name_key(dir, name)),
        sub,
    )
}

/// The small directory (record 1) with an `$ATTRIBUTE_LIST` that names its own root.
#[test]
fn directory_with_an_attribute_list_in_its_own_record_opens() {
    let mut img = common::dir_image();
    let root = index_root_value(
        4096,
        4,
        &[
            entry(SMALL_DIR, "alpha", None),
            entry(SMALL_DIR, "beta", None),
            entry(SMALL_DIR, "gamma", None),
            index_entry(0, None, None),
        ],
    );
    let list = list_entry(0x90, 0, fileref(SMALL_DIR, 1), 1, "$I30");
    put_record(
        &mut img,
        1,
        &dir_record(&[resident(0x20, "", &list), resident(0x90, "$I30", &root)]),
    );
    let vol = Volume::open(&img[..]).unwrap();
    let listed = Directory::open(&vol, SMALL_DIR).unwrap().list().unwrap();
    assert_eq!(names(&listed), SMALL_NAMES);
}

/// The branch directory (record 2) whose `$INDEX_ALLOCATION` lives in extension record 5.
#[test]
fn directory_whose_allocation_is_in_an_extension_record_lists_in_order() {
    let mut img = common::dir_image();
    let b = BRANCH_DIR;
    let root = index_root_value(
        4096,
        4,
        &[
            entry(b, "ccc", Some(0)),
            entry(b, "mmm", Some(4)),
            index_entry(0, None, Some(8)),
        ],
    );
    let mut list = list_entry(0x90, 0, fileref(b, 1), 1, "$I30");
    list.extend(list_entry(0xA0, 0, fileref(5, 1), 2, "$I30"));
    put_record(
        &mut img,
        2,
        &dir_record(&[resident(0x20, "", &list), resident(0x90, "$I30", &root)]),
    );
    let allocation = nonresident_named(
        0xA0,
        "$I30",
        &[0x11, 0x0C, 0x20, 0x00],
        11,
        12288,
        12288,
        12288,
    );
    put_record(
        &mut img,
        5,
        &record_ext(&[allocation], true, 1, fileref(b, 1)),
    );
    let vol = Volume::open(&img[..]).unwrap();
    let dir = Directory::open(&vol, b).unwrap();
    let listed = dir.list().unwrap();
    assert_eq!(names(&listed), BRANCH_NAMES);
    assert_eq!(
        listed[0].reference().to_u64(),
        entry_reference(b, "aaa"),
        "entries come from the allocation in the extension record"
    );
}
