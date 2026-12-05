//! Tests for the `index` rows of `ROADMAP.md`.
//!
//! Every vector is hand-built from the layout in `docs/sources.md`, "Index structures". None comes
//! from a real volume, so a pass says the code follows the notes, not that Windows agrees.
//! Stubs whose row needs fix-ups, `$UpCase`, lookup or path code stay `#[ignore]`d.

#![allow(clippy::cast_possible_truncation)] // hand-built vectors are a few KiB

use ntfskit::Error;
use ntfskit::index::{
    Collation, ENTRY_LAST, ENTRY_SUB_NODE, IndexRecordHeader, IndexRoot, MAX_ENTRIES_PER_NODE,
    NodeHeader,
};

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

#[test]
#[ignore = "ntfs.index.alloc: needs fix-ups from the fixup module"]
fn indx_record_is_read_with_fixups() {}

#[test]
#[ignore = "ntfs.index.alloc: tree walk is not built (M4)"]
fn subnode_outside_allocation_is_refused() {}

#[test]
#[ignore = "ntfs.index.alloc: tree walk is not built (M4)"]
fn tree_loop_and_depth_cap() {}

#[test]
#[ignore = "ntfs.index.lookup: not built (M4)"]
fn finds_a_name_in_a_leaf() {}

#[test]
#[ignore = "ntfs.index.lookup: not built (M4)"]
fn finds_a_name_in_a_branch_entry() {}

#[test]
#[ignore = "ntfs.index.lookup: not built (M4)"]
fn case_insensitive_match_uses_upcase() {}

#[test]
#[ignore = "ntfs.index.lookup: not built (M4)"]
fn listing_yields_each_entry_once() {}

#[test]
#[ignore = "ntfs.path.resolve: not built (M4)"]
fn resolves_windows_system32_config_system() {}

#[test]
#[ignore = "ntfs.path.resolve: not built (M4)"]
fn missing_component_is_not_found() {}

#[test]
#[ignore = "ntfs.path.resolve: not built (M4)"]
fn reparse_point_is_refused() {}

#[test]
#[ignore = "ntfs.path.resolve: not built (M4)"]
fn depth_cap() {}
