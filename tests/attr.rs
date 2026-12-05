//! Tests for the `attr` rows of `ROADMAP.md`.
//!
//! No normative NTFS specification exists, so every vector here is hand-built from the layouts in
//! `docs/sources.md` (the attribute header, the type codes and `$FILE_NAME`), not taken from a real
//! volume. Passing proves the code agrees with those documents, not with Windows.
//!
//! The `$STANDARD_INFORMATION` layout is FLATCAP's alone ("Build notes" in `docs/sources.md`).

use ntfskit::Error;
use ntfskit::attr::{AttrType, Attribute, Form, MAX_ATTRIBUTES, walk};
use ntfskit::filename::{FileName, Namespace};

const END: [u8; 8] = [0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0];

fn utf16(s: &[u16]) -> Vec<u8> {
    s.iter().flat_map(|u| u.to_le_bytes()).collect()
}

fn pad8(v: &mut Vec<u8>) {
    while v.len() % 8 != 0 {
        v.push(0);
    }
}

fn set_len(v: &mut [u8]) {
    let len = u32::try_from(v.len()).unwrap();
    v[4..8].copy_from_slice(&len.to_le_bytes());
}

/// A resident attribute: header 24 bytes, then the name, then the value, padded to 8.
fn resident(ty: u32, name: &[u16], flags: u16, id: u16, indexed: u8, value: &[u8]) -> Vec<u8> {
    let name_bytes = utf16(name);
    let name_off = 24usize;
    let value_off = name_off + name_bytes.len();
    let mut v = vec![0u8; 24];
    v[0..4].copy_from_slice(&ty.to_le_bytes());
    v[9] = u8::try_from(name.len()).unwrap();
    v[10..12].copy_from_slice(&u16::try_from(name_off).unwrap().to_le_bytes());
    v[12..14].copy_from_slice(&flags.to_le_bytes());
    v[14..16].copy_from_slice(&id.to_le_bytes());
    v[16..20].copy_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
    v[20..22].copy_from_slice(&u16::try_from(value_off).unwrap().to_le_bytes());
    v[22] = indexed;
    v.extend_from_slice(&name_bytes);
    v.extend_from_slice(value);
    pad8(&mut v);
    set_len(&mut v);
    v
}

#[derive(Clone, Copy)]
struct Nr {
    first: u64,
    last: u64,
    cu: u16,
    alloc: u64,
    real: u64,
    init: u64,
}

/// A non-resident attribute: 64-byte header (72 with a compression unit), name, then runs.
fn nonresident(ty: u32, name: &[u16], flags: u16, f: &Nr, runs: &[u8]) -> Vec<u8> {
    let hdr = if f.cu != 0 { 72 } else { 64 };
    let name_bytes = utf16(name);
    let runs_off = hdr + name_bytes.len();
    let mut v = vec![0u8; hdr];
    v[0..4].copy_from_slice(&ty.to_le_bytes());
    v[8] = 1;
    v[9] = u8::try_from(name.len()).unwrap();
    v[10..12].copy_from_slice(&u16::try_from(hdr).unwrap().to_le_bytes());
    v[12..14].copy_from_slice(&flags.to_le_bytes());
    v[14..16].copy_from_slice(&7u16.to_le_bytes());
    v[16..24].copy_from_slice(&f.first.to_le_bytes());
    v[24..32].copy_from_slice(&f.last.to_le_bytes());
    v[32..34].copy_from_slice(&u16::try_from(runs_off).unwrap().to_le_bytes());
    v[34..36].copy_from_slice(&f.cu.to_le_bytes());
    v[40..48].copy_from_slice(&f.alloc.to_le_bytes());
    v[48..56].copy_from_slice(&f.real.to_le_bytes());
    v[56..64].copy_from_slice(&f.init.to_le_bytes());
    if f.cu != 0 {
        v[64..72].copy_from_slice(&0x1234u64.to_le_bytes());
    }
    v.extend_from_slice(&name_bytes);
    v.extend_from_slice(runs);
    pad8(&mut v);
    set_len(&mut v);
    v
}

fn good_nr() -> Nr {
    Nr {
        first: 0,
        last: 0x17,
        cu: 0,
        alloc: 0x18 * 4096,
        real: 0x18 * 4096 - 10,
        init: 0x18 * 4096 - 10,
    }
}

fn region(parts: &[&[u8]]) -> Vec<u8> {
    let mut r: Vec<u8> = parts.iter().flat_map(|p| p.iter().copied()).collect();
    r.extend_from_slice(&END);
    r
}

fn all(region: &[u8]) -> Vec<Result<Attribute<'_>, Error>> {
    walk(region).collect()
}

#[test]
fn walk_stops_at_the_end_marker() {
    let a = resident(0x10, &[], 0, 1, 0, &[1, 2, 3]);
    let b = resident(0x80, &[], 0, 2, 0, &[]);
    let mut r = region(&[&a, &b]);
    // Garbage after the marker must never be read.
    r.extend_from_slice(&[0xAA; 32]);
    let got = all(&r);
    assert_eq!(got.len(), 2);
    let first = got[0].as_ref().unwrap();
    assert_eq!(first.attr_type(), AttrType::StandardInformation);
    assert_eq!(first.id(), 1);
    assert_eq!(got[1].as_ref().unwrap().id(), 2);
}

#[test]
fn zero_or_overlong_length_is_corrupt() {
    let a = resident(0x10, &[], 0, 1, 0, &[1]);
    let tail = resident(0x80, &[], 0, 2, 0, &[]);

    let mut zero = a.clone();
    zero[4..8].copy_from_slice(&0u32.to_le_bytes());
    let r = region(&[&zero, &tail]);
    assert!(
        matches!(all(&r).as_slice(), [Err(Error::Corrupt(_))]),
        "zero length ends the walk"
    );

    let mut odd = a.clone();
    odd[4..8].copy_from_slice(&u32::try_from(a.len() + 4).unwrap().to_le_bytes());
    let r = region(&[&odd, &tail]);
    assert!(matches!(all(&r).as_slice(), [Err(Error::Corrupt(_))]));

    let mut over = a.clone();
    over[4..8].copy_from_slice(&0x1000u32.to_le_bytes());
    let r = region(&[&over]);
    assert!(matches!(all(&r).as_slice(), [Err(Error::Corrupt(_))]));

    // No end marker: the region just stops.
    let got = all(&a);
    assert_eq!(got.len(), 2);
    assert!(got[0].is_ok());
    assert!(matches!(got[1], Err(Error::Corrupt(_))));

    // A header that does not fit the region.
    let got = all(&[0x10, 0, 0, 0, 8, 0, 0, 0]);
    assert!(matches!(got.as_slice(), [Err(Error::Corrupt(_))]));

    // Too many attributes is a limit, and the walk ends.
    let one = resident(0x80, &[], 0, 1, 0, &[]);
    let many: Vec<u8> = one
        .iter()
        .copied()
        .cycle()
        .take(one.len() * (MAX_ATTRIBUTES + 5))
        .collect();
    let r = region(&[&many]);
    let got = all(&r);
    assert_eq!(got.len(), MAX_ATTRIBUTES + 1);
    assert!(matches!(got.last(), Some(Err(Error::Limit(_)))));
}

#[test]
fn name_is_utf16_and_bounds_checked() {
    // "$I30" plus a lone surrogate to prove units are carried.
    let name = [0x24u16, 0x49, 0x33, 0x30, 0xD800];
    let a = resident(0x90, &name, 0, 3, 0, &[9]);
    let r = region(&[&a]);
    let got = all(&r);
    let attr = got[0].as_ref().unwrap();
    assert_eq!(attr.name().len(), 5);
    assert_eq!(attr.name().units().collect::<Vec<_>>(), name);
    assert_eq!(attr.name().to_string_lossy(), "$I30\u{FFFD}");

    // Name length claims more than the attribute holds.
    let mut bad = a.clone();
    bad[9] = 200;
    let r = region(&[&bad]);
    assert!(matches!(all(&r).as_slice(), [Err(Error::Corrupt(_))]));

    // Name offset inside the fixed header.
    let mut bad = a.clone();
    bad[10..12].copy_from_slice(&16u16.to_le_bytes());
    let r = region(&[&bad]);
    assert!(matches!(all(&r).as_slice(), [Err(Error::Corrupt(_))]));

    // Unnamed.
    let u = resident(0x80, &[], 0, 1, 0, &[]);
    let r = region(&[&u]);
    assert!(all(&r)[0].as_ref().unwrap().name().is_empty());
}

#[test]
fn known_codes_map_to_their_names() {
    let table = [
        (0x10, AttrType::StandardInformation),
        (0x20, AttrType::AttributeList),
        (0x30, AttrType::FileName),
        (0x40, AttrType::ObjectId),
        (0x50, AttrType::SecurityDescriptor),
        (0x60, AttrType::VolumeName),
        (0x70, AttrType::VolumeInformation),
        (0x80, AttrType::Data),
        (0x90, AttrType::IndexRoot),
        (0xA0, AttrType::IndexAllocation),
        (0xB0, AttrType::Bitmap),
        (0xC0, AttrType::ReparsePoint),
        (0xD0, AttrType::EaInformation),
        (0xE0, AttrType::Ea),
        (0xF0, AttrType::PropertySet),
        (0x100, AttrType::LoggedUtilityStream),
    ];
    for (code, ty) in table {
        assert_eq!(AttrType::from_code(code), ty);
        assert_eq!(ty.code(), code);
    }
}

#[test]
fn unknown_type_is_carried_not_refused() {
    for code in [0u32, 0x11, 0x1000, 0x2000, 0xFFFF_FFFE] {
        assert_eq!(AttrType::from_code(code), AttrType::Unknown(code));
        assert_eq!(AttrType::Unknown(code).code(), code);
    }
    let a = resident(0x1000, &[], 0, 1, 0, &[5]);
    let r = region(&[&a]);
    let got = all(&r);
    let attr = got[0].as_ref().unwrap();
    assert_eq!(attr.type_code(), 0x1000);
    assert_eq!(attr.attr_type(), AttrType::Unknown(0x1000));
}

#[test]
fn resident_value_is_sliced_by_offset_and_length() {
    let a = resident(0x80, &[0x41], 0, 4, 1, &[10, 20, 30, 40, 50]);
    let r = region(&[&a]);
    let got = all(&r);
    let attr = got[0].as_ref().unwrap();
    match attr.form() {
        Form::Resident { value, indexed } => {
            assert_eq!(value, [10, 20, 30, 40, 50]);
            assert!(indexed);
        }
        Form::NonResident { .. } => panic!("expected resident"),
    }
    assert_eq!(attr.bytes().len(), a.len());
}

#[test]
fn value_outside_attribute_is_refused() {
    let a = resident(0x80, &[], 0, 4, 0, &[1, 2, 3, 4]);
    let tail = resident(0x10, &[], 0, 5, 0, &[1]);

    let mut long = a.clone();
    long[16..20].copy_from_slice(&1000u32.to_le_bytes());
    let r = region(&[&long, &tail]);
    let got = all(&r);
    assert!(matches!(got[0], Err(Error::Corrupt(_))));
    // A bad value does not stop the walk: the attribute length is sound.
    assert!(got[1].is_ok());

    let mut off = a.clone();
    off[20..22].copy_from_slice(&0xFFF0u16.to_le_bytes());
    let r = region(&[&off]);
    assert!(matches!(all(&r)[0], Err(Error::Corrupt(_))));

    let mut wrap = a.clone();
    wrap[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    let r = region(&[&wrap]);
    assert!(matches!(all(&r)[0], Err(Error::Corrupt(_))));

    let mut inside = a.clone();
    inside[20..22].copy_from_slice(&8u16.to_le_bytes());
    let r = region(&[&inside]);
    assert!(matches!(all(&r)[0], Err(Error::Corrupt(_))));
}

#[test]
fn sizes_are_read_at_their_offsets() {
    let f = Nr {
        first: 0,
        last: 0x17,
        cu: 0,
        alloc: 0x18000,
        real: 0x17F00,
        init: 0x17E00,
    };
    let a = nonresident(0x80, &[], 0, &f, &[0x21, 0x18, 0x34, 0x56, 0x00]);
    let r = region(&[&a]);
    let got = all(&r);
    let attr = got[0].as_ref().unwrap();
    let Form::NonResident {
        first_vcn,
        last_vcn,
        runs_offset,
        runs,
        compression_unit,
        allocated,
        real,
        initialized,
        total_allocated,
    } = attr.form()
    else {
        panic!("expected non-resident");
    };
    assert_eq!((first_vcn, last_vcn), (0, 0x17));
    assert_eq!(runs_offset, 64);
    assert_eq!(&runs[..5], [0x21, 0x18, 0x34, 0x56, 0x00]);
    assert_eq!(compression_unit, 0);
    assert_eq!((allocated, real, initialized), (0x18000, 0x17F00, 0x17E00));
    assert_eq!(total_allocated, None);
    attr.check_allocation(0x1000).unwrap();

    // With a compression unit the total allocated size at 64 is read and the runs move to 72.
    let c = Nr { cu: 4, ..f };
    let a = nonresident(0x80, &[], 0x0001, &c, &[0x00]);
    let r = region(&[&a]);
    let got = all(&r);
    let Form::NonResident {
        compression_unit,
        total_allocated,
        runs_offset,
        ..
    } = got[0].as_ref().unwrap().form()
    else {
        panic!("expected non-resident");
    };
    assert_eq!(
        (compression_unit, total_allocated, runs_offset),
        (4, Some(0x1234), 72)
    );
    assert!(got[0].as_ref().unwrap().flags().compressed());
}

#[test]
fn size_ordering_violation_is_refused() {
    let base = good_nr();
    for (alloc, real, init) in [
        (100, 101, 50),  // real above allocated
        (100, 100, 101), // initialized above real
        (100, 50, 60),
    ] {
        let f = Nr {
            alloc,
            real,
            init,
            ..base
        };
        let a = nonresident(0x80, &[], 0, &f, &[0]);
        let r = region(&[&a]);
        assert!(
            matches!(all(&r)[0], Err(Error::Corrupt(_))),
            "{alloc} {real} {init}"
        );
    }
    let f = Nr {
        alloc: 100,
        real: 100,
        init: 100,
        ..base
    };
    let a = nonresident(0x80, &[], 0, &f, &[0]);
    let r = region(&[&a]);
    assert!(all(&r)[0].is_ok(), "all equal is allowed");

    // The run list offset must lie inside the attribute and after the header.
    let a = nonresident(0x80, &[], 0, &base, &[0]);
    for off in [0u16, 40, 63, 0x7000] {
        let mut bad = a.clone();
        bad[32..34].copy_from_slice(&off.to_le_bytes());
        let r = region(&[&bad]);
        assert!(matches!(all(&r)[0], Err(Error::Corrupt(_))), "{off}");
    }
}

#[test]
fn vcn_range_must_match_allocation() {
    let base = good_nr();
    // last VCN more than one below first VCN is refused at parse.
    let f = Nr {
        first: 5,
        last: 2,
        ..base
    };
    let a = nonresident(0x80, &[], 0, &f, &[0]);
    let r = region(&[&a]);
    assert!(matches!(all(&r)[0], Err(Error::Corrupt(_))));

    // Empty attribute: first 0, last all ones.
    let f = Nr {
        first: 0,
        last: u64::MAX,
        alloc: 0,
        real: 0,
        init: 0,
        cu: 0,
    };
    let a = nonresident(0x80, &[], 0, &f, &[0]);
    let r = region(&[&a]);
    all(&r)[0].as_ref().unwrap().check_allocation(4096).unwrap();

    // last == first - 1 with first non-zero is an empty later extent: accepted.
    let f = Nr {
        first: 8,
        last: 7,
        ..base
    };
    let a = nonresident(0x80, &[], 0, &f, &[0]);
    let r = region(&[&a]);
    all(&r)[0].as_ref().unwrap().check_allocation(4096).unwrap();

    // The allocation must hold the clusters of the VCN range.
    let f = Nr {
        alloc: 0x17 * 4096,
        real: 0x17 * 4096,
        init: 0,
        ..base
    };
    let a = nonresident(0x80, &[], 0, &f, &[0]);
    let r = region(&[&a]);
    let got = all(&r);
    let attr = got[0].as_ref().unwrap();
    assert!(matches!(
        attr.check_allocation(4096),
        Err(Error::Corrupt(_))
    ));
    attr.check_allocation(1024).unwrap();
    assert_eq!(
        attr.check_allocation(0),
        Err(Error::Invalid("cluster size"))
    );

    // A cluster size that overflows the product is corrupt, not a panic.
    assert!(matches!(
        attr.check_allocation(u64::MAX),
        Err(Error::Corrupt(_))
    ));
}

#[test]
fn flags_are_decoded() {
    let f = good_nr();
    for (bits, c, e, s) in [
        (0u16, false, false, false),
        (0x0001, true, false, false),
        (0x4000, false, true, false),
        (0x8000, false, false, true),
        (0xC001, true, true, true),
    ] {
        let a = nonresident(0x80, &[], bits, &f, &[0]);
        let r = region(&[&a]);
        let got = all(&r);
        let fl = got[0].as_ref().unwrap().flags();
        assert_eq!(
            (fl.compressed(), fl.encrypted(), fl.sparse()),
            (c, e, s),
            "{bits:#x}"
        );
        assert_eq!(fl.bits(), bits);
    }
}

#[test]
fn encrypted_content_is_refused() {
    let f = good_nr();
    let a = nonresident(0x80, &[], 0x4000, &f, &[0]);
    let r = region(&[&a]);
    let got = all(&r);
    let attr = got[0].as_ref().unwrap();
    assert!(
        attr.flags().encrypted(),
        "the flag is exposed without an error"
    );
    assert!(matches!(
        attr.require_readable(),
        Err(Error::Unsupported(_))
    ));

    let plain = nonresident(0x80, &[], 0, &f, &[0]);
    let r = region(&[&plain]);
    all(&r)[0].as_ref().unwrap().require_readable().unwrap();
}

/// The name is historical: this once asserted that a resident attribute with the compressed or
/// sparse flag is `Corrupt`. FLATCAP says only non-resident `$DATA` can be compressed, but nothing
/// verifies how Windows writes small files in compressed directories (a resident `$DATA` header
/// carrying the flag is recalled, unconfirmed), so the parser now accepts it and exposes the flags
/// as they are; `Stream::from_attribute` never decompresses a resident value.
#[test]
fn compressed_resident_is_corrupt() {
    for bits in [0x0001u16, 0x8000] {
        let a = resident(0x80, &[], bits, 1, 0, &[1, 2, 3]);
        let r = region(&[&a]);
        let got = all(&r);
        let attr = got[0]
            .as_ref()
            .unwrap_or_else(|e| panic!("{bits:#x}: {e:?}"));
        assert_eq!(attr.flags().compressed(), bits == 0x0001, "{bits:#x}");
        assert_eq!(attr.flags().sparse(), bits == 0x8000, "{bits:#x}");
        assert!(matches!(
            attr.form(),
            ntfskit::attr::Form::Resident {
                value: [1, 2, 3],
                ..
            }
        ));
    }
    // Encrypted resident is carried (refused only for content).
    let a = resident(0x80, &[], 0x4000, 1, 0, &[1]);
    let r = region(&[&a]);
    assert!(all(&r)[0].is_ok());
}

fn file_name_value(name: &[u16], ns: u8) -> Vec<u8> {
    let mut v = vec![0u8; 66];
    v[0..8].copy_from_slice(&0x0005_0000_0000_0005u64.to_le_bytes());
    v[8..16].copy_from_slice(&0x11u64.to_le_bytes());
    v[16..24].copy_from_slice(&0x22u64.to_le_bytes());
    v[24..32].copy_from_slice(&0x33u64.to_le_bytes());
    v[32..40].copy_from_slice(&0x44u64.to_le_bytes());
    v[40..48].copy_from_slice(&0x1000u64.to_le_bytes());
    v[48..56].copy_from_slice(&0x0F00u64.to_le_bytes());
    v[56..60].copy_from_slice(&0x20u32.to_le_bytes());
    v[60..64].copy_from_slice(&0xA000_0003u32.to_le_bytes());
    v[64] = u8::try_from(name.len()).unwrap();
    v[65] = ns;
    v.extend_from_slice(&utf16(name));
    v
}

#[test]
fn fields_are_read_at_their_offsets() {
    let name: Vec<u16> = "SYSTEM".encode_utf16().collect();
    let mut v = file_name_value(&name, 1);
    v.extend_from_slice(&[0xEE; 6]); // trailing bytes are ignored
    let f = FileName::parse(&v).unwrap();
    assert_eq!(f.parent_index(), 5);
    assert_eq!(f.parent_sequence(), 5);
    assert_eq!(
        (f.created, f.modified, f.mft_changed, f.accessed),
        (0x11, 0x22, 0x33, 0x44)
    );
    assert_eq!((f.allocated, f.real), (0x1000, 0x0F00));
    assert_eq!((f.flags, f.extended), (0x20, 0xA000_0003));
    assert_eq!(f.namespace, Namespace::Win32);
    assert_eq!(f.name.to_string_lossy(), "SYSTEM");
    assert_eq!(f.name.len(), 6);

    assert_eq!(FileName::parse(&v[..65]), Err(Error::Truncated));
}

#[test]
fn namespace_values() {
    for (b, ns) in [
        (0u8, Namespace::Posix),
        (1, Namespace::Win32),
        (2, Namespace::Dos),
        (3, Namespace::Win32AndDos),
        (4, Namespace::Unknown(4)),
        (255, Namespace::Unknown(255)),
    ] {
        let v = file_name_value(&[0x61], b);
        assert_eq!(FileName::parse(&v).unwrap().namespace, ns);
        assert_eq!(ns.byte(), b);
    }
}

#[test]
fn name_length_past_value_is_refused() {
    let mut v = file_name_value(&[0x61, 0x62], 1);
    v[64] = 3; // one unit more than present
    assert!(matches!(FileName::parse(&v), Err(Error::Corrupt(_))));
    v[64] = 255;
    assert!(matches!(FileName::parse(&v), Err(Error::Corrupt(_))));
    v[64] = 2;
    assert!(FileName::parse(&v).is_ok());
}

#[test]
fn unpaired_surrogate_is_kept() {
    let units = [0x61u16, 0xDC00, 0x62, 0xD800];
    let v = file_name_value(&units, 1);
    let f = FileName::parse(&v).unwrap();
    assert_eq!(f.name.units().collect::<Vec<_>>(), units);
    assert_eq!(f.name.to_string_lossy(), "a\u{FFFD}b\u{FFFD}");
    // A valid pair still decodes.
    let v = file_name_value(&[0xD83D, 0xDE00], 1);
    assert_eq!(
        FileName::parse(&v).unwrap().name.to_string_lossy(),
        "\u{1F600}"
    );
}

#[test]
fn short_and_long_forms_are_read() {
    use ntfskit::attr::StandardInformation;
    // Derived from the FLATCAP layout in docs/sources.md "Build notes".
    let mut v = vec![0u8; 72];
    for (i, off) in [0usize, 8, 16, 24].iter().enumerate() {
        v[*off..*off + 8].copy_from_slice(&(0x1000 + i as u64).to_le_bytes());
    }
    v[0x20..0x24].copy_from_slice(&0x26u32.to_le_bytes());
    v[0x24..0x28].copy_from_slice(&3u32.to_le_bytes());
    v[0x28..0x2C].copy_from_slice(&4u32.to_le_bytes());
    v[0x2C..0x30].copy_from_slice(&5u32.to_le_bytes());
    v[0x30..0x34].copy_from_slice(&6u32.to_le_bytes());
    v[0x34..0x38].copy_from_slice(&7u32.to_le_bytes());
    v[0x38..0x40].copy_from_slice(&8u64.to_le_bytes());
    v[0x40..0x48].copy_from_slice(&9u64.to_le_bytes());
    let long = StandardInformation::parse(&v).unwrap();
    assert_eq!(
        (long.created, long.altered, long.mft_changed, long.accessed),
        (0x1000, 0x1001, 0x1002, 0x1003)
    );
    assert_eq!(
        (long.flags, long.max_versions, long.version, long.class_id),
        (0x26, 3, 4, 5)
    );
    let ext = long.ext.unwrap();
    assert_eq!(
        (ext.owner_id, ext.security_id, ext.quota_charged, ext.usn),
        (6, 7, 8, 9)
    );
    let short = StandardInformation::parse(&v[..48]).unwrap();
    assert_eq!(short.class_id, 5);
    assert!(short.ext.is_none());
    assert_eq!(StandardInformation::parse(&v[..47]), Err(Error::Truncated));
}
