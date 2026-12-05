//! Tests for the `record` rows of `ROADMAP.md` (`ntfs.record.header`, `.fixup`, `.reference`).
//!
//! Every vector here is **hand-built from the layout in `docs/sources.md`** (secondary documents;
//! no normative layout exists). None was taken from, or checked against, a real NTFS volume, so a
//! pass means "the code matches the documented layout", not "this reads Windows".

use ntfskit::Error;
use ntfskit::fixup;
use ntfskit::record::{FileRecord, FileReference};

const USN: u16 = 0x0007;

fn put16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

/// A 1,024-byte record: array at 0x30 with count 3, number 7, originals 0x2211 and 0x4433, whose
/// block tails (510 and 1022) hold the number as if freshly read from disk.
fn record() -> Vec<u8> {
    let mut b = vec![0u8; 1024];
    b[..4].copy_from_slice(b"FILE");
    put16(&mut b, 4, 0x30);
    put16(&mut b, 6, 3);
    put64(&mut b, 8, 0x1122_3344_5566_7788);
    put16(&mut b, 16, 5); // sequence
    put16(&mut b, 18, 2); // hard links
    put16(&mut b, 20, 0x38); // first attribute
    put16(&mut b, 22, 0x0003); // in use, directory
    put32(&mut b, 24, 0x100); // bytes in use
    put32(&mut b, 28, 1024); // bytes allocated
    put64(&mut b, 32, 0x0003_0000_0000_0099); // base reference: index 0x99, sequence 3
    put16(&mut b, 40, 9); // next attribute id
    put16(&mut b, 0x30, USN);
    put16(&mut b, 0x32, 0x2211);
    put16(&mut b, 0x34, 0x4433);
    b[0x38..0x3C].copy_from_slice(&[0xFF; 4]);
    put16(&mut b, 510, USN);
    put16(&mut b, 1022, USN);
    b
}

#[test]
fn fields_are_read_at_their_offsets() {
    let raw = record();
    let r = FileRecord::parse(&raw, fixup::DEFAULT_BLOCK_SIZE).unwrap();
    assert_eq!(r.lsn(), 0x1122_3344_5566_7788);
    assert_eq!(r.sequence(), 5);
    assert_eq!(r.hard_link_count(), 2);
    assert_eq!(r.first_attribute_offset(), 0x38);
    assert_eq!(r.flags(), 3);
    assert!(r.in_use() && r.is_directory());
    assert_eq!(r.bytes_in_use(), 0x100);
    assert_eq!(r.bytes_allocated(), 1024);
    assert_eq!(r.base_reference().index(), 0x99);
    assert_eq!(r.base_reference().sequence(), 3);
    assert_eq!(r.next_attribute_id(), 9);
    assert_eq!(r.attributes_region().len(), 0x100 - 0x38);
    assert_eq!(&r.attributes_region()[..4], &[0xFF; 4]);
    assert_eq!(r.bytes().len(), 1024);
}

#[test]
fn baad_and_bad_magic_are_refused() {
    let mut raw = record();
    raw[..4].copy_from_slice(b"BAAD");
    assert!(matches!(
        FileRecord::parse(&raw, 512),
        Err(Error::Corrupt(_))
    ));
    raw[..4].copy_from_slice(b"INDX");
    assert!(matches!(
        FileRecord::parse(&raw, 512),
        Err(Error::Invalid(_))
    ));
    raw[..4].copy_from_slice(b"file");
    assert!(matches!(
        FileRecord::parse(&raw, 512),
        Err(Error::Invalid(_))
    ));
    assert_eq!(FileRecord::parse(b"FIL", 512), Err(Error::Truncated));
    assert_eq!(FileRecord::parse(b"FILE", 512), Err(Error::Truncated));
}

#[test]
fn sizes_and_offsets_are_bounds_checked() {
    let bad = |edit: &dyn Fn(&mut Vec<u8>)| {
        let mut raw = record();
        edit(&mut raw);
        assert!(FileRecord::parse(&raw, 512).is_err());
    };
    // bytes in use above bytes allocated
    bad(&|b| put32(b, 24, 1025));
    // bytes allocated differs from the record length
    bad(&|b| put32(b, 28, 512));
    bad(&|b| put32(b, 28, 2048));
    // first attribute: before the header end, unaligned, at or past bytes in use, huge
    bad(&|b| put16(b, 20, 0x28));
    bad(&|b| put16(b, 20, 0x39));
    bad(&|b| put16(b, 20, 0x100));
    bad(&|b| put16(b, 20, 0xFFF8));
    // a record shorter than the header
    assert_eq!(
        FileRecord::parse(b"FILE\0\0\0\0", 512),
        Err(Error::Truncated)
    );
    // bytes in use equal to the first attribute offset leaves no attribute: refused
    bad(&|b| put32(b, 24, 0x38));
    // the largest valid bytes in use is accepted
    let mut raw = record();
    put32(&mut raw, 24, 1024);
    assert!(FileRecord::parse(&raw, 512).is_ok());
}

#[test]
fn flag_names_conflict_is_resolved() {
    // 0x04 and 0x08 are exposed as raw bits only; unnamed bits survive in `flags()`.
    let mut raw = record();
    put16(&mut raw, 22, 0x0004);
    let r = FileRecord::parse(&raw, 512).unwrap();
    assert!(r.flag_0004() && !r.flag_0008() && !r.in_use() && !r.is_directory());
    put16(&mut raw, 22, 0x0008 | 0x8000);
    let r = FileRecord::parse(&raw, 512).unwrap();
    assert!(r.flag_0008() && !r.flag_0004());
    assert_eq!(r.flags(), 0x8008);
}

#[test]
fn restores_originals_into_a_copy() {
    let raw = record();
    let r = FileRecord::parse(&raw, 512).unwrap();
    // the caller's buffer is untouched
    assert_eq!(raw, record());
    assert_eq!(&r.bytes()[510..512], &[0x11, 0x22]);
    assert_eq!(&r.bytes()[1022..1024], &[0x33, 0x44]);
    // everything else is identical
    assert_eq!(&r.bytes()[..510], &raw[..510]);
    assert_eq!(&r.bytes()[512..1022], &raw[512..1022]);
    // the free function works in place
    let mut b = record();
    fixup::apply(&mut b, 0x30, 3, 512).unwrap();
    assert_eq!(&b[510..512], &[0x11, 0x22]);
    assert_eq!(&b[1022..1024], &[0x33, 0x44]);
}

#[test]
fn mismatched_tail_is_corrupt() {
    for tail in [510, 1022] {
        let mut b = record();
        put16(&mut b, tail, 0x0008);
        let before = b.clone();
        assert_eq!(
            fixup::apply(&mut b, 0x30, 3, 512),
            Err(Error::Corrupt("update sequence mismatch"))
        );
        // nothing was restored, even for the block that matched
        assert_eq!(b, before);
        assert!(matches!(FileRecord::parse(&b, 512), Err(Error::Corrupt(_))));
    }
}

#[test]
fn array_past_the_record_is_refused() {
    let mut b = record();
    assert_eq!(fixup::apply(&mut b, 1022, 3, 512), Err(Error::Truncated));
    assert_eq!(
        fixup::apply(&mut b, usize::MAX, 3, 512),
        Err(Error::Truncated)
    );
    // an array that overlaps a tail is refused, as is one inside the signature and offsets
    assert!(matches!(
        fixup::apply(&mut b, 508, 3, 512),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        fixup::apply(&mut b, 4, 3, 512),
        Err(Error::Invalid(_))
    ));
    // through the parser: header says the array is at 0x3FE
    let mut raw = record();
    put16(&mut raw, 4, 0x3FE);
    assert!(FileRecord::parse(&raw, 512).is_err());
}

#[test]
fn count_not_matching_record_size_is_refused() {
    for count in [0usize, 1, 2, 4, 65535] {
        let mut b = record();
        assert!(
            matches!(
                fixup::apply(&mut b, 0x30, count, 512),
                Err(Error::Invalid(_))
            ),
            "count {count}"
        );
    }
    // a bad block size is refused; so is a record that is not a whole number of blocks
    let mut b = record();
    assert!(fixup::apply(&mut b, 0x30, 3, 0).is_err());
    assert!(fixup::apply(&mut b, 0x30, 3, 500).is_err());
    assert!(fixup::apply(&mut b, 0x30, 3, 4).is_err());
    assert!(fixup::apply(&mut b[..1000], 0x30, 3, 512).is_err());
    // the same record at a 1,024-byte stride has two values, and then only block 1 is restored
    fixup::apply(&mut b, 0x30, 2, 1024).unwrap();
    assert_eq!(&b[1022..], &[0x11, 0x22]);
    assert_eq!(&b[510..512], &USN.to_le_bytes());
    // via the parser, a header with the wrong count
    let mut raw = record();
    put16(&mut raw, 6, 2);
    assert!(FileRecord::parse(&raw, 512).is_err());
}

#[test]
fn four_kib_record_with_4096_blocks_works() {
    // A 4,096-byte record protected in 4,096-byte blocks has one block and count 2 (the 4Kn
    // stride is an open question; this only shows block_size is honoured).
    let mut b = vec![0u8; 4096];
    put16(&mut b, 0x30, USN);
    put16(&mut b, 0x32, 0xBEEF);
    put16(&mut b, 4094, USN);
    fixup::apply(&mut b, 0x30, 2, 4096).unwrap();
    assert_eq!(&b[4094..], &[0xEF, 0xBE]);
}

#[test]
fn index_is_the_low_48_bits() {
    let r = FileReference::from_u64(0x0005_AABB_CCDD_EEFF);
    assert_eq!(r.index(), 0xAABB_CCDD_EEFF);
    assert_eq!(r.sequence(), 5);
    assert_eq!(r.to_u64(), 0x0005_AABB_CCDD_EEFF);
    assert_eq!(FileReference::new(0xAABB_CCDD_EEFF, 5), Ok(r));
    assert!(FileReference::new(1 << 48, 0).is_err());
    assert_eq!(FileReference::from_u64(u64::MAX).sequence(), 0xFFFF);
    assert_eq!(FileReference::from_u64(u64::MAX).index(), (1 << 48) - 1);
}

#[test]
fn stale_sequence_is_refused() {
    let rec = FileRecord::parse(&record(), 512).unwrap(); // sequence 5
    assert_eq!(
        FileReference::new(4, 5).unwrap().check_against(&rec),
        Ok(())
    );
    assert!(matches!(
        FileReference::new(4, 4).unwrap().check_against(&rec),
        Err(Error::Invalid(_))
    ));
    assert!(FileReference::new(4, 6).unwrap().is_stale(5));
    assert!(!FileReference::new(4, 5).unwrap().is_stale(5));
}

#[test]
fn high_64_of_the_128_bit_form_must_be_zero() {
    let low = 0x0002_0000_0000_0010u64;
    assert_eq!(
        FileReference::from_u128(u128::from(low)),
        Ok(FileReference::from_u64(low))
    );
    assert!(FileReference::from_u128(u128::from(low) | (1u128 << 64)).is_err());
    assert!(FileReference::from_u128(u128::from(low) | (1u128 << 127)).is_err());
}
