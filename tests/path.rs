//! Tests for `$UpCase` folding and path resolution (rows `ntfs.index.lookup`, `ntfs.path.resolve`).
//!
//! Derived, not real: the image comes from `tests/common/pathimg.rs`, built from the secondary
//! layouts in `docs/sources.md`. The `$UpCase` table layout and its use for `$I30` order are an
//! inference there, so a pass says the code follows that inference, not that Windows agrees.

mod common;

use core::cmp::Ordering;

use ntfskit::Error;
use ntfskit::dir::Directory;
use ntfskit::filename::Namespace;
use ntfskit::path::{self, MAX_UPCASE_BYTES, UpCase};
use ntfskit::volume::Volume;

use common::p;

fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn vol(img: &[u8]) -> Volume<&[u8]> {
    Volume::open(img).unwrap()
}

/// Offset of record 10's non-resident header in the image (attribute at 0x38).
fn upcase_attr(field: usize) -> usize {
    100 * common::CLUSTER + 10 * 1024 + 0x38 + field
}

#[test]
fn load_reads_the_table_from_record_10() {
    let img = common::path_image();
    let up = UpCase::load(&vol(&img)).unwrap();
    assert_eq!(up.fold(u16::from(b'a')), u16::from(b'A'));
    assert_eq!(up.fold(u16::from(b'A')), u16::from(b'A'));
    assert_eq!(up.fold(0xE9), 0xC9);
    assert_eq!(up.fold(0x3C3), 0x3A3);
    assert_eq!(up.fold(0x4E2D), 0x4E2D);
}

#[test]
fn load_refuses_an_odd_size_and_an_oversize_table() {
    let mut img = common::path_image();
    // Real size and initialized size 131,071: odd.
    img[upcase_attr(48)..upcase_attr(48) + 8].copy_from_slice(&131_071u64.to_le_bytes());
    img[upcase_attr(56)..upcase_attr(56) + 8].copy_from_slice(&131_071u64.to_le_bytes());
    assert_eq!(
        UpCase::load(&vol(&img)),
        Err(Error::Invalid("$UpCase size"))
    );
    // 128 KiB plus 2 bytes: over the cap, refused before allocating.
    let mut img = common::path_image();
    let big = MAX_UPCASE_BYTES + 2;
    // Enough clusters (0x81) to hold it, so the stream itself is well formed.
    img[upcase_attr(64) + 1] = 0x81;
    img[upcase_attr(24)] = 128;
    for (field, value) in [(40, 0x81 * 1024), (48, big), (56, big)] {
        img[upcase_attr(field)..upcase_attr(field) + 8].copy_from_slice(&value.to_le_bytes());
    }
    // (The size check in `load` only guards the allocation; `from_bytes` repeats it, so removing
    // the guard in `load` is not observable here.)
    assert_eq!(UpCase::load(&vol(&img)), Err(Error::Limit("$UpCase size")));
    assert_eq!(
        UpCase::from_bytes(&vec![0u8; usize::try_from(big).unwrap()]),
        Err(Error::Limit("$UpCase size"))
    );
}

#[test]
fn short_table_maps_a_missing_unit_to_itself() {
    // Two entries: unit 0 -> 0x41, unit 1 -> 0x42. Everything else has no entry.
    let up = UpCase::from_bytes(&[0x41, 0, 0x42, 0]).unwrap();
    assert_eq!(up.fold(0), 0x41);
    assert_eq!(up.fold(1), 0x42);
    assert_eq!(up.fold(2), 2);
    assert_eq!(up.fold(0x61), 0x61);
    assert_eq!(
        UpCase::from_bytes(&[0x41]),
        Err(Error::Invalid("$UpCase size"))
    );
    assert_eq!(UpCase::from_bytes(&[]), Err(Error::Invalid("$UpCase size")));
}

#[test]
fn ascii_and_identity_fallbacks() {
    let a = UpCase::ascii();
    assert_eq!(a.fold(0x7A), 0x5A);
    assert_eq!(a.fold(0xE9), 0xE9);
    assert!(a.eq_folded(&u("abc"), &u("ABC")));
    let i = UpCase::identity();
    assert!(!i.eq_folded(&u("abc"), &u("ABC")));
}

#[test]
fn folded_comparison_with_non_ascii_entries() {
    let img = common::path_image();
    let up = UpCase::load(&vol(&img)).unwrap();
    assert!(up.eq_folded(&u("caf\u{e9}"), &u("CAF\u{c9}")));
    assert!(up.eq_folded(&u("\u{3c3}"), &u("\u{3a3}")));
    assert!(!up.eq_folded(&u("cafe"), &u("caf\u{e9}")));
    // Unit-wise first, then by length.
    assert_eq!(up.compare(&u("ab"), &u("AC")), Ordering::Less);
    assert_eq!(up.compare(&u("ab"), &u("ABC")), Ordering::Less);
    assert_eq!(up.compare(&u("b"), &u("AB")), Ordering::Greater);
    assert_eq!(up.compare(&u("Ab"), &u("aB")), Ordering::Equal);
    // The ASCII fallback does not know the accented pair.
    assert!(!UpCase::ascii().eq_folded(&u("caf\u{e9}"), &u("CAF\u{c9}")));
}

#[test]
fn non_ascii_name_resolves_through_the_table() {
    let img = common::path_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    let r = path::resolve(&v, &up, "CAF\u{c9}").unwrap().unwrap();
    assert_eq!(r.index, p::SECURITY);
    assert_eq!(path::resolve(&v, &up, "cafe").unwrap(), None);
    // With only ASCII folding the accented spelling is a different name.
    assert_eq!(
        path::resolve(&v, &UpCase::ascii(), "CAF\u{c9}").unwrap(),
        None
    );
}

#[test]
fn stale_reference_is_refused() {
    let img = common::path_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    assert_eq!(
        path::resolve(&v, &up, "Misc/Stale"),
        Err(Error::Invalid("stale file reference"))
    );
}

#[test]
fn record_not_in_use_is_refused() {
    let img = common::path_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    assert_eq!(
        path::resolve(&v, &up, "Misc/Gone"),
        Err(Error::Invalid("file record not in use"))
    );
}

#[test]
fn dot_dot_is_refused_and_dot_is_dropped() {
    let img = common::path_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    assert_eq!(
        path::resolve(&v, &up, "Windows\\..\\Windows"),
        Err(Error::Invalid("'..' in a path"))
    );
    assert_eq!(
        path::resolve(&v, &up, "..").unwrap_err(),
        Error::Invalid("'..' in a path")
    );
    let r = path::resolve(&v, &up, "\\.\\Windows//./System32\\")
        .unwrap()
        .unwrap();
    assert_eq!(r.index, p::SYSTEM32);
    let root = path::resolve(&v, &up, "").unwrap().unwrap();
    assert_eq!(root.index, p::ROOT);
}

#[test]
fn dos_and_win32_names_reach_the_same_record() {
    let img = common::path_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    let long = path::resolve(&v, &up, "program files").unwrap().unwrap();
    let short = path::resolve(&v, &up, "progra~1").unwrap().unwrap();
    assert_eq!(long.index, p::PROGRAM_FILES);
    assert_eq!(short.index, p::PROGRAM_FILES);
}

#[test]
fn win32_name_is_preferred_over_a_dos_name_that_folds_equal() {
    let img = common::path_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    let d = Directory::open(&v, p::BOTH).unwrap();
    // The descent stops at the first folded match, the DOS entry, which is stored first.
    let fast = path::lookup_fast(&d, &up, &u("File")).unwrap().unwrap();
    assert_eq!(fast.file_name().unwrap().namespace, Namespace::Dos);
    assert_eq!(fast.reference().index(), p::SECURITY);
    // `lookup` and `resolve` prefer the Win32 entry.
    let best = path::lookup(&d, &up, &u("File")).unwrap().unwrap();
    assert_eq!(best.file_name().unwrap().namespace, Namespace::Win32);
    assert_eq!(best.reference().index(), p::SYSTEM);
    let r = path::resolve(&v, &up, "misc/both/FILE").unwrap().unwrap();
    assert_eq!(r.index, p::SYSTEM);
}

#[test]
fn an_exact_posix_name_wins_among_names_that_differ_only_in_case() {
    let img = common::posix_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    let d = Directory::open(&v, p::POSIX).unwrap();
    let target = |name: &str| {
        path::lookup(&d, &up, &u(name))
            .unwrap()
            .unwrap()
            .reference()
            .index()
    };
    // The descent stops at `Foo` (first folded match in tree order) even for `foo`.
    let fast = path::lookup_fast(&d, &up, &u("foo")).unwrap().unwrap();
    assert_eq!(fast.reference().index(), p::SYSTEM);
    // `lookup` finds each exact name; `FOO` matches neither exactly, so the first in tree order.
    assert_eq!(target("foo"), p::SECURITY);
    assert_eq!(target("Foo"), p::SYSTEM);
    assert_eq!(target("FOO"), p::SYSTEM);
    assert_eq!(target("bar"), p::PROGRAM_FILES);
    let scanned = path::lookup_scan(&d, &up, &u("foo")).unwrap().unwrap();
    assert_eq!(scanned.reference().index(), p::SECURITY);
}

#[test]
fn a_name_the_descent_misses_is_found_by_the_scan() {
    let img = common::path_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    // `scr` stores "b" before "a": the ordered descent compares "a" with "b", sees Less at a
    // leaf and stops.
    let d = Directory::open(&v, p::SCR).unwrap();
    assert_eq!(path::lookup_fast(&d, &up, &u("A")).unwrap(), None);
    let scanned = path::lookup_scan(&d, &up, &u("A")).unwrap().unwrap();
    assert_eq!(scanned.reference().index(), p::SYSTEM);
    assert_eq!(path::lookup(&d, &up, &u("A")).unwrap(), Some(scanned));
    let r = path::resolve(&v, &up, "Misc\\SCR\\a").unwrap().unwrap();
    assert_eq!(r.index, p::SYSTEM);
}

#[test]
fn a_file_used_as_a_directory_is_invalid() {
    let img = common::path_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    assert_eq!(
        path::resolve(&v, &up, "Windows/System32/config/SYSTEM/x"),
        Err(Error::Invalid("record is not a directory"))
    );
}

#[test]
fn read_file_checks_the_cap_before_allocating() {
    let img = common::path_image();
    let v = vol(&img);
    let up = UpCase::load(&v).unwrap();
    let path_ = "Windows/System32/config/SYSTEM";
    let len = common::SYSTEM_DATA.len() as u64;
    assert_eq!(
        path::read_file(&v, &up, path_, len - 1),
        Err(Error::Limit("file size over the caller's cap"))
    );
    assert_eq!(
        path::read_file(&v, &up, path_, len).unwrap().unwrap(),
        common::SYSTEM_DATA
    );
    // A directory has no default `$DATA`.
    assert_eq!(path::read_file(&v, &up, "Windows", 100).unwrap(), None);
}

// ---- a `$REPARSE_POINT` that lives in an extension record ------------------------------------

/// A list for `Misc\\Linkb`: its `$DATA` in the base record, then `extra` entries.
fn linkb_list(extra: &[(u32, u64)]) -> Vec<u8> {
    let base = common::fileref(p::WITH_ATTR, 1);
    let mut v = common::list_entry(0x80, 0, base, 1, "");
    for &(ty, record) in extra {
        v.extend(common::list_entry(ty, 0, common::fileref(record, 1), 1, ""));
    }
    v
}

fn resolve_linkb(img: &[u8]) -> Result<Option<u64>, Error> {
    let v = vol(img);
    let up = UpCase::load(&v).unwrap();
    path::resolve(&v, &up, "Misc/Linkb").map(|r| r.map(|r| r.index))
}

/// A non-resident list attribute of `size` bytes in the one cluster at `REPARSE_LIST_LCN`.
fn nonresident_list(size: u64, clusters: u64) -> Vec<u8> {
    // One run: 1 cluster at LCN 280 (0x0118).
    common::nonresident(
        0x20,
        &[0x21, u8::try_from(clusters).unwrap(), 0x18, 0x01, 0x00],
        clusters - 1,
        clusters * 1024,
        size,
        size,
    )
}

#[test]
fn a_reparse_attribute_named_only_by_a_resident_list_is_unsupported() {
    let list = linkb_list(&[(0xC0, common::REPARSE_EXT)]);
    let img = common::reparse_list_image(common::resident(0x20, "", &list), &[]);
    assert_eq!(
        resolve_linkb(&img),
        Err(Error::Unsupported("reparse point"))
    );
}

#[test]
fn a_reparse_attribute_named_only_by_a_non_resident_list_is_unsupported() {
    let list = linkb_list(&[(0xC0, common::REPARSE_EXT)]);
    let img = common::reparse_list_image(nonresident_list(list.len() as u64, 1), &list);
    assert_eq!(
        resolve_linkb(&img),
        Err(Error::Unsupported("reparse point"))
    );
}

#[test]
fn a_list_without_a_reparse_entry_resolves() {
    let list = linkb_list(&[(0x30, common::REPARSE_EXT)]);
    let img = common::reparse_list_image(common::resident(0x20, "", &list), &[]);
    assert_eq!(resolve_linkb(&img), Ok(Some(p::WITH_ATTR)));
}

#[test]
fn a_malformed_list_is_an_error_when_looking_for_a_reparse_point() {
    // A good reparse entry followed by 8 bytes that cannot hold an entry: still an error.
    for first in [0xC0u32, 0x30] {
        let mut list = linkb_list(&[(first, common::REPARSE_EXT)]);
        list.extend([0u8; 8]);
        let img = common::reparse_list_image(common::resident(0x20, "", &list), &[]);
        assert_eq!(
            resolve_linkb(&img),
            Err(Error::Corrupt("attribute list entry past the value"))
        );
    }
}

#[test]
fn an_oversize_list_is_refused_when_looking_for_a_reparse_point() {
    // 1 MiB plus 1 byte, in a run list that covers it (the image is grown: 1,025 clusters from 280
    // do not fit the 300-cluster image).
    let size = ntfskit::volume::MAX_LIST_BYTES + 1;
    let clusters = size.div_ceil(1024);
    let [lo, hi] = u16::try_from(clusters).unwrap().to_le_bytes();
    let list = common::nonresident(
        0x20,
        &[0x22, lo, hi, 0x18, 0x01, 0x00],
        clusters - 1,
        clusters * 1024,
        size,
        size,
    );
    let mut img = common::reparse_list_image(list, &[]);
    img.resize(1400 * common::CLUSTER, 0);
    img[40..48].copy_from_slice(&2800u64.to_le_bytes());
    assert_eq!(
        resolve_linkb(&img),
        Err(Error::Limit("attribute list size"))
    );
}
