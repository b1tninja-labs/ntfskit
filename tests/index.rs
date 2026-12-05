//! Tests for the `index` rows of `ROADMAP.md`.
//!
//! Every vector is hand-built from the layout in `docs/sources.md`, "Index structures". None comes
//! from a real volume, so a pass says the code follows the notes, not that Windows agrees.
//! Stubs whose row needs fix-ups, `$UpCase`, lookup or path code stay `#[ignore]`d.

#![allow(clippy::cast_possible_truncation)] // hand-built vectors are a few KiB

mod common;
mod volimg;

use ntfskit::Error;
use ntfskit::dir::{self, DirEntry, DirIndex, Directory, MAX_DEPTH, vcn_unit};
use ntfskit::index::{
    Collation, ENTRY_LAST, ENTRY_SUB_NODE, IndexRecordHeader, IndexRoot, MAX_ENTRIES_PER_NODE,
    NodeHeader,
};
use ntfskit::path::{self, UpCase};
use ntfskit::volume::Volume;

fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// One entry: reference, key bytes, flags word (full 4 bytes), optional sub-node VCN.
fn entry(reference: u64, key: &[u8], flags: u32, vcn: Option<u64>) -> Vec<u8> {
    let mut len = (16 + key.len()).div_ceil(8) * 8;
    if vcn.is_some() {
        len += 8;
    }
    let mut e = vec![0u8; len];
    put64(&mut e, 0, reference);
    put16(&mut e, 8, len as u16);
    put16(&mut e, 10, key.len() as u16);
    put32(&mut e, 12, flags);
    e[16..16 + key.len()].copy_from_slice(key);
    if let Some(v) = vcn {
        put64(&mut e, len - 8, v);
    }
    e
}

/// A root value: header, node header, entries.
fn root(indexed: u32, collation: u32, entries: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = entries.concat();
    let mut v = vec![0u8; 32];
    put32(&mut v, 0, indexed);
    put32(&mut v, 4, collation);
    put32(&mut v, 8, 4096);
    v[12] = 1;
    put32(&mut v, 16, 16);
    put32(&mut v, 20, 16 + body.len() as u32);
    put32(&mut v, 24, 16 + body.len() as u32);
    v.extend(body);
    v
}

/// An INDX record of 4096 bytes with the given VCN and entries (no fix-up applied or needed).
fn record(vcn: u64, entries: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = entries.concat();
    let mut v = vec![0u8; 4096];
    v[..4].copy_from_slice(b"INDX");
    put16(&mut v, 4, 40);
    put16(&mut v, 6, 9);
    put64(&mut v, 8, 77);
    put64(&mut v, 16, vcn);
    put32(&mut v, 24, 16);
    put32(&mut v, 28, 16 + body.len() as u32);
    put32(&mut v, 32, 4096 - 24);
    v[40..40 + body.len()].copy_from_slice(&body);
    v
}

fn last() -> Vec<u8> {
    entry(0, &[], ENTRY_LAST, None)
}

#[test]
fn root_header_is_read() {
    let v = root(0x30, 1, &[entry(5, b"abcdefgh", 0, None), last()]);
    let r = IndexRoot::parse(&v).unwrap();
    assert_eq!(r.indexed_type, 0x30);
    assert_eq!(r.collation(), Collation::Filename);
    assert_eq!(r.index_record_size, 4096);
    assert_eq!(r.clusters_per_record_raw, 1);
    assert!(!r.node.is_branch());
    assert_eq!(r.node.first_entry_offset, 16);
    assert_eq!(r.require_file_name_index(), Ok(()));
    let es: Vec<_> = r.entries().collect::<Result<_, _>>().unwrap();
    assert_eq!(es.len(), 2);
    assert_eq!(es[0].file_reference, 5);
    assert_eq!(es[0].key, Some(&b"abcdefgh"[..]));

    let rec = record(3, &[last()]);
    let h = IndexRecordHeader::parse(&rec).unwrap();
    assert_eq!((h.usa_offset, h.usa_count, h.lsn, h.vcn), (40, 9, 77, 3));
}

#[test]
fn unknown_collation_is_unsupported() {
    assert_eq!(Collation::from_u32(0x13), Collation::U32Array);
    assert_eq!(Collation::from_u32(0x99), Collation::Unknown(0x99));
    assert_eq!(Collation::from_u32(0x99).to_u32(), 0x99);
    assert!(matches!(
        Collation::Unknown(7).require_known(),
        Err(Error::Unsupported(_))
    ));
    let v = root(0x30, 0x99, &[last()]);
    let r = IndexRoot::parse(&v).unwrap();
    assert!(matches!(
        r.require_file_name_index(),
        Err(Error::Unsupported(_))
    ));
    let v = root(0x10, 1, &[last()]);
    assert!(matches!(
        IndexRoot::parse(&v).unwrap().require_file_name_index(),
        Err(Error::Unsupported(_))
    ));
    let v = root(0x30, 0, &[last()]);
    assert!(matches!(
        IndexRoot::parse(&v).unwrap().require_file_name_index(),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn node_offsets_are_bounds_checked() {
    let good = root(0x30, 1, &[last()]);
    assert_eq!(IndexRoot::parse(&good[..20]), Err(Error::Truncated));
    assert_eq!(
        IndexRoot::parse(&good[..good.len() - 1]),
        Err(Error::Truncated)
    );
    let mut v = good.clone();
    put32(&mut v, 16, 8); // first entry inside the header
    assert!(matches!(IndexRoot::parse(&v), Err(Error::Corrupt(_))));
    let mut v = good.clone();
    put32(&mut v, 16, 40); // first entry past the total size
    assert!(matches!(IndexRoot::parse(&v), Err(Error::Corrupt(_))));
    let mut v = good.clone();
    put32(&mut v, 24, 16); // allocated below total
    assert!(matches!(IndexRoot::parse(&v), Err(Error::Corrupt(_))));
    let mut v = good;
    put32(&mut v, 20, u32::MAX);
    put32(&mut v, 24, u32::MAX);
    assert_eq!(IndexRoot::parse(&v), Err(Error::Truncated));
    assert_eq!(
        NodeHeader::parse(&[0u8; 8], usize::MAX),
        Err(Error::Truncated)
    );
}

#[test]
fn vcn_mismatch_is_corrupt() {
    let rec = record(3, &[last()]);
    let h = IndexRecordHeader::parse(&rec).unwrap();
    assert_eq!(h.check_vcn(3), Ok(()));
    assert!(matches!(h.check_vcn(4), Err(Error::Corrupt(_))));
    let mut bad = rec;
    bad[0] = b'X';
    assert!(matches!(
        IndexRecordHeader::parse(&bad),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn entry_fields_are_read() {
    let rec = record(
        0,
        &[
            entry(
                0x0001_0000_0000_0042,
                b"0123456789",
                ENTRY_SUB_NODE,
                Some(9),
            ),
            entry(7, b"k", 0, None),
            entry(0, &[], ENTRY_LAST | ENTRY_SUB_NODE, Some(12)),
        ],
    );
    let h = IndexRecordHeader::parse(&rec).unwrap();
    assert!(!h.node.is_branch());
    let es: Vec<_> = h.entries(&rec).collect::<Result<_, _>>().unwrap();
    assert_eq!(es.len(), 3);
    assert_eq!(es[0].file_reference, 0x0001_0000_0000_0042);
    assert_eq!(es[0].length, 40);
    assert_eq!(es[0].key_length, 10);
    assert_eq!(es[0].key, Some(&b"0123456789"[..]));
    assert_eq!(es[0].sub_node_vcn, Some(9));
    assert!(es[0].has_sub_node() && !es[0].is_last());
    assert_eq!(es[1].key, Some(&b"k"[..]));
    assert_eq!(es[1].sub_node_vcn, None);
    assert_eq!(es[2].sub_node_vcn, Some(12));
    assert!(es[2].is_last());
}

#[test]
fn last_entry_has_no_key() {
    // A non-zero key length on the last entry is not read as a key.
    let mut l = entry(0, &[], ENTRY_LAST, None);
    put16(&mut l, 10, 8);
    let v = root(0x30, 1, &[entry(5, b"a", 0, None), l]);
    let r = IndexRoot::parse(&v).unwrap();
    let es: Vec<_> = r.entries().collect::<Result<_, _>>().unwrap();
    assert_eq!(es[1].key, None);
    // Iteration ends after the last entry.
    let mut it = r.entries();
    assert!(it.next().is_some() && it.next().is_some());
    assert!(it.next().is_none());
}

#[test]
fn zero_or_overlong_entry_is_corrupt() {
    let first_err = |first: Vec<u8>| {
        let v = root(0x30, 1, &[first, last()]);
        let r = IndexRoot::parse(&v).unwrap();
        let mut it = r.entries();
        let e = it.next().unwrap();
        // The iterator ends after an error: never loops.
        assert!(it.next().is_none());
        e.unwrap_err()
    };
    let base = || entry(5, b"abcdefgh", 0, None);
    for len in [0u16, 8, 28, 0x1000] {
        let mut e = base();
        put16(&mut e, 8, len);
        assert!(matches!(first_err(e), Error::Corrupt(_)), "length {len}");
    }
    // key past the entry
    let mut e = base();
    put16(&mut e, 10, 100);
    assert!(matches!(first_err(e), Error::Corrupt(_)));
    // key overlapping the sub-node VCN
    let mut e = entry(5, b"abcdefgh", ENTRY_SUB_NODE, Some(1));
    put16(&mut e, 10, 16);
    assert!(matches!(first_err(e), Error::Corrupt(_)));
    // sub-node flag on a 16-byte entry
    assert!(matches!(
        first_err(entry(0, &[], ENTRY_SUB_NODE, None)),
        Error::Corrupt(_)
    ));
    // no last entry before the node end: the first entry is fine, then the walk ends
    let v = root(0x30, 1, &[base()]);
    let r = IndexRoot::parse(&v).unwrap();
    let mut it = r.entries();
    assert!(it.next().unwrap().is_ok());
    assert!(matches!(it.next(), Some(Err(Error::Corrupt(_)))));
    assert!(it.next().is_none());
}

#[test]
fn entry_cap_stops_a_long_walk() {
    let n = MAX_ENTRIES_PER_NODE + 5;
    let entries: Vec<Vec<u8>> = (0..n).map(|_| entry(1, &[], 0, None)).collect();
    let v = root(0x30, 1, &entries);
    let r = IndexRoot::parse(&v).unwrap();
    let results: Vec<_> = r.entries().collect();
    assert_eq!(results.len(), MAX_ENTRIES_PER_NODE + 1);
    assert!(matches!(results.last(), Some(Err(Error::Limit(_)))));
}

#[test]
fn flag_width_conflict_is_resolved() {
    // Flags as one byte followed by padding (FLATCAP) and as a 4-byte word (LIBFSNTFS) read the
    // same; garbage in the upper three bytes is ignored.
    for upper in [0u32, 0xAB00, 0xFFFF_FF00, 0x0100_0000] {
        let sub = entry(1, b"abcdefgh", ENTRY_SUB_NODE | upper, Some(5));
        let lst = entry(0, &[], ENTRY_LAST | upper, None);
        let v = root(0x30, 1, &[sub, lst]);
        let r = IndexRoot::parse(&v).unwrap();
        let es: Vec<_> = r.entries().collect::<Result<_, _>>().unwrap();
        assert_eq!(es[0].flags, ENTRY_SUB_NODE);
        assert_eq!(es[0].sub_node_vcn, Some(5));
        assert!(es[1].is_last());
        assert_eq!(es[1].flags, ENTRY_LAST);
    }
    // Node flags and clusters-per-record: low bits / low byte only.
    let mut v = root(0x30, 1, &[last()]);
    put32(&mut v, 28, 0xFFFF_FF01);
    put32(&mut v, 12, 0xAABB_CC08);
    let r = IndexRoot::parse(&v).unwrap();
    assert!(r.node.is_branch());
    assert_eq!(r.node.flags, 1);
    assert_eq!(r.clusters_per_record_raw, 8);
    put32(&mut v, 28, 0xFFFF_FF00);
    assert!(!IndexRoot::parse(&v).unwrap().node.is_branch());
}

// ---- Tree walk, listing and lookup (`src/dir.rs`). Derived images, case-sensitive only. ----

fn binary(a: &[u16], b: &[u16]) -> core::cmp::Ordering {
    a.cmp(b)
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn key_entry(name: &str, sub: Option<u64>) -> Vec<u8> {
    let key = common::file_name_key(5, name);
    common::index_entry(1, Some(&key), sub)
}

fn last_entry(sub: Option<u64>) -> Vec<u8> {
    common::index_entry(0, None, sub)
}

fn names(entries: &[DirEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|e| e.file_name().unwrap().name.to_string_lossy())
        .collect()
}

fn walk_all(root: &[u8], alloc: Option<&[u8]>, unit: u64) -> Result<Vec<DirEntry>, Error> {
    DirIndex::new(root, alloc, unit)?.walk()?.collect()
}

/// A root with one last entry pointing at VCN 0, over records of `size` bytes.
fn root_to_vcn0(size: u32) -> Vec<u8> {
    let raw = if size == 512 { 0xF7 } else { 4 };
    common::index_root_value(size, raw, &[last_entry(Some(0))])
}

#[test]
fn indx_record_is_read_with_fixups() {
    // 20 entries of 128 bytes from byte 64: the fourth covers bytes 448..576, so the block tail
    // at 510 falls inside its key's allocated-size field.
    let entries: Vec<Vec<u8>> = (0..20)
        .map(|k| key_entry(&format!("file_{k:015}"), None))
        .chain([last_entry(None)])
        .collect();
    let rec = common::indx_record(0, 4096, &entries);
    // On disk the tails hold the update sequence number, not the data.
    assert_eq!(rec[510..512], common::INDX_USN.to_le_bytes());
    assert_eq!(rec[4094..4096], common::INDX_USN.to_le_bytes());
    let got = walk_all(&root_to_vcn0(4096), Some(&rec), 4096).unwrap();
    assert_eq!(got.len(), 20);
    for (k, e) in got.iter().enumerate() {
        let f = e.file_name().unwrap();
        assert_eq!(f.name.to_string_lossy(), format!("file_{k:015}"));
        assert_eq!(f.allocated, common::KEY_ALLOCATED, "entry {k}");
        assert_eq!(f.real, 0x99);
    }
    // A tail that is not the update sequence number is corruption, not a silent pass.
    let mut bad = rec;
    bad[1022] ^= 0xFF;
    assert!(matches!(
        walk_all(&root_to_vcn0(4096), Some(&bad), 4096),
        Err(Error::Corrupt(_))
    ));
}

#[test]
fn walk_refuses_a_record_at_the_wrong_vcn_or_signature() {
    let root = root_to_vcn0(512);
    let wrong = common::indx_record(7, 512, &[last_entry(None)]);
    assert!(matches!(
        walk_all(&root, Some(&wrong), 512),
        Err(Error::Corrupt(_))
    ));
    let mut sig = common::indx_record(0, 512, &[last_entry(None)]);
    sig[0] = b'X';
    assert!(matches!(
        walk_all(&root, Some(&sig), 512),
        Err(Error::Invalid(_))
    ));
    // The node's allocated size may not run past the record.
    let mut big = common::indx_record(0, 512, &[last_entry(None)]);
    put32(&mut big, 32, 5000);
    assert!(matches!(
        walk_all(&root, Some(&big), 512),
        Err(Error::Corrupt(_))
    ));
}

#[test]
fn subnode_outside_allocation_is_refused() {
    let leaf = common::indx_record(0, 4096, &[key_entry("a", None), last_entry(None)]);
    let corrupt = |root: &[u8], alloc: Option<&[u8]>| {
        assert!(
            matches!(walk_all(root, alloc, 4096), Err(Error::Corrupt(_))),
            "{root:?}"
        );
    };
    let to = |vcn: u64| common::index_root_value(4096, 4, &[last_entry(Some(vcn))]);
    // VCN 0 is inside, VCN 1 is one whole record past the end.
    assert_eq!(walk_all(&to(0), Some(&leaf), 4096).unwrap().len(), 1);
    corrupt(&to(1), Some(&leaf));
    // Overflowing arithmetic is refused, not wrapped.
    corrupt(&to(u64::MAX), Some(&leaf));
    corrupt(&to(u64::MAX / 4096 + 1), Some(&leaf));
    // A record cut short by one byte is outside.
    corrupt(&to(0), Some(&leaf[..4095]));
    // A sub-node with no allocation at all.
    corrupt(&to(0), None);
}

#[test]
fn tree_loop_and_depth_cap() {
    let root = root_to_vcn0(512);
    // A node whose last entry points at itself.
    let selfloop = common::indx_record(0, 512, &[last_entry(Some(0))]);
    assert!(matches!(
        walk_all(&root, Some(&selfloop), 512),
        Err(Error::Corrupt(_))
    ));
    // 0 -> 1 -> 0.
    let mut two = common::indx_record(0, 512, &[last_entry(Some(1))]);
    two.extend(common::indx_record(1, 512, &[last_entry(Some(0))]));
    assert!(matches!(
        walk_all(&root, Some(&two), 512),
        Err(Error::Corrupt(_))
    ));
    // One node under two parents is a loop in the sense that matters: it would be listed twice.
    let leaf = common::indx_record(0, 512, &[key_entry("a", None), last_entry(None)]);
    let twice =
        common::index_root_value(512, 0xF7, &[key_entry("m", Some(0)), last_entry(Some(0))]);
    assert!(matches!(
        walk_all(&twice, Some(&leaf), 512),
        Err(Error::Corrupt(_))
    ));
    // A chain of `n` records below the root: the root is depth 1, so MAX_DEPTH - 1 records fit
    // and one more is over the cap.
    let chain = |n: usize| {
        let mut a = Vec::new();
        for vcn in 0..n {
            let entries = if vcn + 1 == n {
                vec![key_entry("deep", None), last_entry(None)]
            } else {
                vec![last_entry(Some(vcn as u64 + 1))]
            };
            a.extend(common::indx_record(vcn as u64, 512, &entries));
        }
        a
    };
    let ok = walk_all(&root, Some(&chain(MAX_DEPTH - 1)), 512).unwrap();
    assert_eq!(names(&ok), ["deep"]);
    assert!(matches!(
        walk_all(&root, Some(&chain(MAX_DEPTH)), 512),
        Err(Error::Limit(_))
    ));
    // The lookup descent has the same guards.
    let index = DirIndex::new(&root, Some(&selfloop[..]), 512).unwrap();
    assert!(matches!(
        index.lookup_with(&units("a"), binary),
        Err(Error::Corrupt(_))
    ));
    let long = chain(MAX_DEPTH);
    let index = DirIndex::new(&root, Some(&long[..]), 512).unwrap();
    assert!(matches!(
        index.lookup_with(&units("zzz"), binary),
        Err(Error::Limit(_))
    ));
}

#[test]
fn walk_ends_after_an_error() {
    let root = root_to_vcn0(512);
    let selfloop = common::indx_record(0, 512, &[last_entry(Some(0))]);
    let index = DirIndex::new(&root, Some(&selfloop[..]), 512).unwrap();
    let mut it = index.walk().unwrap();
    assert!(matches!(it.next(), Some(Err(Error::Corrupt(_)))));
    assert!(it.next().is_none());
}

#[test]
fn dir_index_refuses_bad_roots() {
    let none = None::<&[u8]>;
    let good = common::index_root_value(4096, 4, &[last_entry(None)]);
    assert!(DirIndex::new(&good, none, 1024).is_ok());
    assert!(matches!(
        DirIndex::new(&good, none, 0),
        Err(Error::Invalid(_))
    ));
    for size in [0u32, 100, 1000, (1 << 20) + 512] {
        let mut v = good.clone();
        put32(&mut v, 8, size);
        assert!(
            matches!(DirIndex::new(&v, none, 1024), Err(Error::Invalid(_))),
            "{size}"
        );
    }
    let mut v = good.clone();
    put32(&mut v, 4, 0x99);
    assert!(matches!(
        DirIndex::new(&v, none, 1024),
        Err(Error::Unsupported(_))
    ));
    let mut v = good;
    put32(&mut v, 0, 0x10);
    assert!(matches!(
        DirIndex::new(&v, none, 1024),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn vcn_unit_is_cluster_or_sector() {
    // UNVERIFIED rule (see the dir module documentation): this pins the choice, not the format.
    assert_eq!(vcn_unit(4096, 1024, 512), 1024);
    assert_eq!(vcn_unit(1024, 1024, 512), 1024);
    assert_eq!(vcn_unit(512, 1024, 512), 512);
    assert_eq!(vcn_unit(4096, 4096, 512), 4096);
}

fn vol(img: &[u8]) -> Volume<&[u8]> {
    Volume::open(img).unwrap()
}

#[test]
fn listing_yields_each_entry_once() {
    let img = common::dir_image();
    let v = vol(&img);
    let listed = dir::list(&v, common::BRANCH_DIR).unwrap();
    assert_eq!(listed.len(), common::BRANCH_NAMES.len());
    let mut got = names(&listed);
    got.sort();
    got.dedup();
    assert_eq!(got.len(), common::BRANCH_NAMES.len(), "an entry came twice");
    let mut want: Vec<String> = common::BRANCH_NAMES
        .iter()
        .map(|n| (*n).to_string())
        .collect();
    want.sort();
    assert_eq!(got, want);
    // The reference of every entry is the one the image gave it.
    for e in &listed {
        let name = e.file_name().unwrap().name.to_string_lossy();
        assert_eq!(
            e.reference().to_u64(),
            common::entry_reference(common::BRANCH_DIR, &name)
        );
    }
}

#[test]
fn listing_is_in_tree_order() {
    let img = common::dir_image();
    let v = vol(&img);
    // Branch entries ("ccc", "mmm") come after everything in the sub-node to their left and before
    // the sub-node to their right; "Zed" is last-but-one because the tree is in folded order.
    assert_eq!(
        names(&dir::list(&v, common::BRANCH_DIR).unwrap()),
        common::BRANCH_NAMES
    );
    assert_eq!(
        names(&dir::list(&v, common::SMALL_DIR).unwrap()),
        common::SMALL_NAMES
    );
    // The sector-unit directory: records of 512 bytes at VCN 0 and 1 of one 1,024-byte cluster.
    assert_eq!(
        names(&dir::list(&v, common::SECTOR_DIR).unwrap()),
        common::SECTOR_NAMES
    );
}

#[test]
fn directory_open_refuses_non_directories() {
    let img = common::dir_image();
    let v = vol(&img);
    assert!(matches!(
        dir::list(&v, common::PLAIN_FILE),
        Err(Error::Invalid(_))
    ));
    assert!(dir::list(&v, 1000).is_err());
}

#[test]
fn finds_a_name_in_a_leaf() {
    let img = common::dir_image();
    let v = vol(&img);
    let d = Directory::open(&v, common::SMALL_DIR).unwrap();
    let hit = d.lookup(&units("beta")).unwrap().unwrap();
    assert_eq!(
        hit.reference().to_u64(),
        common::entry_reference(common::SMALL_DIR, "beta")
    );
    assert_eq!(hit.file_name().unwrap().name.to_string_lossy(), "beta");
    // Case-sensitive, exact: no fold, no prefix, no empty match.
    for miss in ["Beta", "BETA", "bet", "betaa", ""] {
        assert_eq!(d.lookup(&units(miss)).unwrap(), None, "{miss:?}");
    }
    // A leaf at the allocation level too (the "kkk" entry lives in a record at VCN 4).
    let b = Directory::open(&v, common::BRANCH_DIR).unwrap();
    assert!(b.lookup(&units("kkk")).unwrap().is_some());
    assert_eq!(b.lookup(&units("nope")).unwrap(), None);
}

#[test]
fn finds_a_name_in_a_branch_entry() {
    let img = common::dir_image();
    let v = vol(&img);
    let d = Directory::open(&v, common::BRANCH_DIR).unwrap();
    // "ccc" is a key of the root, "mmm" too: a branch entry is a match, not only a separator.
    for name in ["ccc", "mmm"] {
        let scan = d.lookup(&units(name)).unwrap().unwrap();
        let desc = d.lookup_with(&units(name), binary).unwrap().unwrap();
        assert_eq!(scan, desc);
        assert_eq!(
            scan.reference().to_u64(),
            common::entry_reference(common::BRANCH_DIR, name)
        );
    }
    // Leaves under each sub-node, by descent.
    for name in ["aaa", "bbb", "ddd", "kkk", "nnn", "zzz"] {
        let hit = d.lookup_with(&units(name), binary).unwrap();
        assert!(hit.is_some(), "{name}");
    }
    assert_eq!(d.lookup_with(&units("fff"), binary).unwrap(), None);
    assert_eq!(d.lookup_with(&units("~~~"), binary).unwrap(), None);
}

#[test]
fn lookup_with_descends_instead_of_scanning() {
    let img = common::dir_image();
    let v = vol(&img);
    let d = Directory::open(&v, common::BRANCH_DIR).unwrap();
    let calls = core::cell::Cell::new(0usize);
    let counting = |a: &[u16], b: &[u16]| {
        calls.set(calls.get() + 1);
        a.cmp(b)
    };
    // ccc (greater), mmm (greater), then the last entry's node: nnn, Zed, zzz (equal) = 5 of 10.
    assert!(d.lookup_with(&units("zzz"), counting).unwrap().is_some());
    assert_eq!(calls.get(), 5);
}

#[test]
fn binary_descent_can_miss() {
    // The tree is written in folded order (Zed between nnn and zzz). A binary comparator descends
    // left of "ccc" and misses it; the exact lookup scans and finds it; a comparator that folds
    // ASCII case, standing in for $UpCase, descends correctly.
    let img = common::dir_image();
    let v = vol(&img);
    let d = Directory::open(&v, common::BRANCH_DIR).unwrap();
    assert_eq!(d.lookup_with(&units("Zed"), binary).unwrap(), None);
    assert!(d.lookup(&units("Zed")).unwrap().is_some());
    let fold = |a: &[u16], b: &[u16]| {
        let f = |s: &[u16]| -> Vec<u16> {
            s.iter()
                .map(|&u| {
                    if (0x41..=0x5A).contains(&u) {
                        u + 32
                    } else {
                        u
                    }
                })
                .collect()
        };
        f(a).cmp(&f(b))
    };
    assert!(d.lookup_with(&units("Zed"), fold).unwrap().is_some());
    // Folded comparison also matches a different spelling, which is the caller's policy.
    assert!(d.lookup_with(&units("ZED"), fold).unwrap().is_some());
    assert_eq!(d.lookup(&units("ZED")).unwrap(), None);
}

fn units_of(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `$UpCase` as read from the derived image (the table layout is an inference, see `path`).
fn up(v: &Volume<&[u8]>) -> UpCase {
    UpCase::load(v).unwrap()
}

#[test]
fn case_insensitive_match_uses_upcase() {
    let img = common::path_image();
    let v = vol(&img);
    let upcase = up(&v);
    let d = Directory::open(&v, common::p::CONFIG).unwrap();
    // Exact lookup is case-sensitive; the folded descent and the folded scan are not.
    assert_eq!(d.lookup(&units_of("system")).unwrap(), None);
    let fast = path::lookup_fast(&d, &upcase, &units_of("system"))
        .unwrap()
        .unwrap();
    assert_eq!(fast.reference().index(), common::p::SYSTEM);
    let scan = path::lookup_scan(&d, &upcase, &units_of("sYsTeM"))
        .unwrap()
        .unwrap();
    assert_eq!(
        scan,
        path::lookup(&d, &upcase, &units_of("SYSTEM"))
            .unwrap()
            .unwrap()
    );
    // Without the table the identity fold does not match.
    assert_eq!(
        path::lookup(&d, &UpCase::identity(), &units_of("system")).unwrap(),
        None
    );
}

#[test]
fn resolves_windows_system32_config_system() {
    let img = common::path_image();
    let v = vol(&img);
    let upcase = up(&v);
    let r = path::resolve(&v, &upcase, r"\windows\SYSTEM32/Config\system")
        .unwrap()
        .unwrap();
    assert_eq!(r.index, common::p::SYSTEM);
    let data = path::read_file(&v, &upcase, "Windows/System32/config/SYSTEM", 1 << 20)
        .unwrap()
        .unwrap();
    assert_eq!(data, common::SYSTEM_DATA);
}

#[test]
fn missing_component_is_not_found() {
    let img = common::path_image();
    let v = vol(&img);
    let upcase = up(&v);
    assert_eq!(
        path::resolve(&v, &upcase, r"Windows\Nope\config").unwrap(),
        None
    );
    assert_eq!(path::resolve(&v, &upcase, "Nope").unwrap(), None);
    assert_eq!(
        path::read_file(&v, &upcase, "Windows/Nope", 10).unwrap(),
        None
    );
}

#[test]
fn reparse_point_is_refused() {
    let img = common::path_image();
    let v = vol(&img);
    let upcase = up(&v);
    // The flag in the directory entry.
    let flagged = path::resolve(&v, &upcase, "Misc/Linka").unwrap_err();
    assert_eq!(flagged, Error::Unsupported("reparse point"));
    // The attribute on the record.
    let attr = path::resolve(&v, &upcase, r"Misc\Linkb\x").unwrap_err();
    assert_eq!(attr, Error::Unsupported("reparse point"));
}

#[test]
fn depth_cap() {
    let img = common::path_image();
    let v = vol(&img);
    let upcase = up(&v);
    let at_cap = "Loop/".repeat(path::MAX_DEPTH);
    let r = path::resolve(&v, &upcase, &at_cap).unwrap().unwrap();
    assert_eq!(r.index, common::p::LOOP);
    let over = "Loop/".repeat(path::MAX_DEPTH + 1);
    assert_eq!(
        path::resolve(&v, &upcase, &over),
        Err(Error::Limit("path depth"))
    );
}

/// `Directory::open` counts a sub-node VCN as 512 bytes when the index record is smaller than the
/// cluster, even where the volume's sectors are 4,096 bytes (the rule is unverified; see
/// `dir.rs`). Here the records sit at byte 0 and byte 4,096 of the allocation, VCN 0 and VCN 8.
#[test]
fn small_index_records_count_vcns_in_512_byte_units_on_a_4kn_volume() {
    let img = volimg::wide_dir_image();
    let v = vol(&img);
    assert_eq!(v.boot().bytes_per_sector(), 4096);
    assert_eq!(v.boot().cluster_size(), 8192);
    assert_eq!(
        names(&dir::list(&v, volimg::WIDE_DIR).unwrap()),
        volimg::WIDE_NAMES
    );
}
