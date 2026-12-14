//! A tiny NTFS-shaped volume builder for the integration tests.
//!
//! **Derived, not real.** Every byte is built by hand from the layouts in `docs/sources.md`
//! (secondary documents); no real volume was read, so a test that passes on this image shows only
//! that the code follows those layouts.
//!
//! Geometry: 512-byte sectors, 1,024-byte clusters, 256 sectors (128 clusters), 1,024-byte file
//! records. The MFT is eight records at cluster 4. Record 0 is `$MFT`, record 1 has a resident
//! default stream, record 2 a non-resident one (two clusters at 16, a sparse cluster, one cluster
//! at 20, initialized size 3,500), record 3 a resident stream named `ads`.
#![allow(dead_code)]

mod pathimg;
#[allow(unused_imports)]
pub use pathimg::*;

pub const CLUSTER: usize = 1024;
pub const MFT_LCN: usize = 4;
pub const DATA_LCN: usize = 16;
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

fn pad8(v: &mut Vec<u8>) {
    while v.len() % 8 != 0 {
        v.push(0);
    }
}

/// A resident attribute with an optional UTF-16 name.
pub fn resident(ty: u32, name: &str, value: &[u8]) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    resident_units(ty, &units, value)
}

/// As [`resident`], with the name as UTF-16 code units (which need not be valid UTF-16).
pub fn resident_units(ty: u32, units: &[u16], value: &[u8]) -> Vec<u8> {
    let name_off = 24usize;
    let value_off = (name_off + units.len() * 2).next_multiple_of(8);
    let mut a = vec![0u8; value_off];
    put32(&mut a, 0, ty);
    a[8] = 0;
    a[9] = u8::try_from(units.len()).unwrap();
    put16(&mut a, 10, if units.is_empty() { 0 } else { 24 });
    put16(&mut a, 14, 1);
    put32(&mut a, 16, u32::try_from(value.len()).unwrap());
    put16(&mut a, 20, u16::try_from(value_off).unwrap());
    for (i, u) in units.iter().enumerate() {
        put16(&mut a, name_off + i * 2, *u);
    }
    a.extend_from_slice(value);
    pad8(&mut a);
    let len = a.len();
    put32(&mut a, 4, u32::try_from(len).unwrap());
    a
}

/// A non-resident, unnamed attribute with the given run list bytes.
pub fn nonresident(
    ty: u32,
    runs: &[u8],
    last_vcn: u64,
    allocated: u64,
    real: u64,
    initialized: u64,
) -> Vec<u8> {
    let mut a = vec![0u8; 64];
    put32(&mut a, 0, ty);
    a[8] = 1;
    put16(&mut a, 14, 2);
    put64(&mut a, 16, 0);
    put64(&mut a, 24, last_vcn);
    put16(&mut a, 32, 64);
    put64(&mut a, 40, allocated);
    put64(&mut a, 48, real);
    put64(&mut a, 56, initialized);
    a.extend_from_slice(runs);
    pad8(&mut a);
    let len = a.len();
    put32(&mut a, 4, u32::try_from(len).unwrap());
    a
}

/// A 1,024-byte record holding `attrs`, with fix-ups applied as on disk.
pub fn record(attrs: &[Vec<u8>], in_use: bool) -> Vec<u8> {
    let mut b = vec![0u8; 1024];
    b[..4].copy_from_slice(b"FILE");
    put16(&mut b, 4, 0x30);
    put16(&mut b, 6, 3);
    put16(&mut b, 16, 1);
    put16(&mut b, 18, 1);
    put16(&mut b, 20, 0x38);
    put16(&mut b, 22, u16::from(in_use));
    put32(&mut b, 28, 1024);
    let mut at = 0x38usize;
    for a in attrs {
        b[at..at + a.len()].copy_from_slice(a);
        at += a.len();
    }
    b[at..at + 4].copy_from_slice(&[0xFF; 4]);
    at += 8;
    put32(&mut b, 24, u32::try_from(at).unwrap());
    // Fix-ups: the array holds the number then the two original tails.
    let t1 = [b[510], b[511]];
    let t2 = [b[1022], b[1023]];
    put16(&mut b, 0x30, USN);
    b[0x32..0x34].copy_from_slice(&t1);
    b[0x34..0x36].copy_from_slice(&t2);
    put16(&mut b, 510, USN);
    put16(&mut b, 1022, USN);
    b
}

/// The disk byte at data cluster `lcn`, offset `i`: a pattern that differs per cluster.
pub fn pattern(lcn: usize, i: usize) -> u8 {
    u8::try_from((lcn * 31 + i) % 251).unwrap()
}

/// The volume image.
pub fn image() -> Vec<u8> {
    let mut v = vec![0u8; 128 * CLUSTER];
    // Boot sector.
    v[0..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
    v[3..11].copy_from_slice(b"NTFS    ");
    put16(&mut v, 11, 512);
    v[13] = 2;
    put64(&mut v, 40, 256);
    put64(&mut v, 48, MFT_LCN as u64);
    put64(&mut v, 56, 3);
    v[64] = 0xF6; // 1,024-byte records
    v[68] = 1;
    v[510] = 0x55;
    v[511] = 0xAA;
    // MFT: eight records at cluster 4.
    let recs = [
        record(
            &[nonresident(
                0x80,
                &[0x11, 0x08, 0x04, 0x00],
                7,
                8192,
                8192,
                8192,
            )],
            true,
        ),
        record(&[resident(0x80, "", b"hello hive")], true),
        record(
            &[nonresident(
                0x80,
                &[0x11, 0x02, 0x10, 0x01, 0x01, 0x11, 0x01, 0x04, 0x00],
                3,
                4096,
                4096,
                3500,
            )],
            true,
        ),
        record(
            &[resident(0x80, "", b"main"), resident(0x80, "ads", b"alt")],
            true,
        ),
    ];
    for (i, r) in recs.iter().enumerate() {
        let at = MFT_LCN * CLUSTER + i * 1024;
        v[at..at + 1024].copy_from_slice(r);
    }
    // Data clusters 16, 17 and 20.
    for lcn in [16usize, 17, 20] {
        for i in 0..CLUSTER {
            v[lcn * CLUSTER + i] = pattern(lcn, i);
        }
    }
    v
}

/// The expected content of record 2's stream (4,096 bytes).
pub fn expected_stream_two(img: &[u8]) -> Vec<u8> {
    let mut e = vec![0u8; 4096];
    e[..2048].copy_from_slice(&img[16 * CLUSTER..18 * CLUSTER]);
    // Cluster 2 is sparse; cluster 3 is initialized only up to 3,500.
    e[3072..3500].copy_from_slice(&img[20 * CLUSTER..20 * CLUSTER + 428]);
    e
}

// ---- Directory images (derived; additive: nothing above this line changed) ----

/// The update sequence number written into index records.
pub const INDX_USN: u16 = 0x0005;

/// The `allocated size` field every [`file_name_key`] carries: its bytes sit at body offsets 40 to
/// 47, so a record whose block tail falls there shows a missing fix-up.
pub const KEY_ALLOCATED: u64 = 0x1122_3344_5566_7788;

/// A `$FILE_NAME` body with the given parent and name (Win32 namespace).
pub fn file_name_key(parent: u64, name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut k = vec![0u8; 66 + units.len() * 2];
    put64(&mut k, 0, parent);
    put64(&mut k, 40, KEY_ALLOCATED);
    put64(&mut k, 48, 0x99);
    k[64] = u8::try_from(units.len()).unwrap();
    k[65] = 1;
    for (i, u) in units.iter().enumerate() {
        put16(&mut k, 66 + i * 2, *u);
    }
    k
}

/// One index entry. `key` is `None` for the last entry; `sub` is a sub-node VCN.
pub fn index_entry(reference: u64, key: Option<&[u8]>, sub: Option<u64>) -> Vec<u8> {
    let key_len = key.map_or(0, <[u8]>::len);
    let mut len = (16 + key_len).next_multiple_of(8);
    if sub.is_some() {
        len += 8;
    }
    let mut e = vec![0u8; len];
    put64(&mut e, 0, reference);
    put16(&mut e, 8, u16::try_from(len).unwrap());
    put16(&mut e, 10, u16::try_from(key_len).unwrap());
    let flags = u32::from(sub.is_some()) | if key.is_none() { 2 } else { 0 };
    put32(&mut e, 12, flags);
    if let Some(k) = key {
        e[16..16 + k.len()].copy_from_slice(k);
    }
    if let Some(v) = sub {
        put64(&mut e, len - 8, v);
    }
    e
}

fn any_sub_node(entries: &[Vec<u8>]) -> bool {
    entries.iter().any(|e| e[12] & 1 != 0)
}

/// An `$INDEX_ROOT` value for a file-name index (type 0x30, collation 1).
pub fn index_root_value(record_size: u32, clusters_raw: u8, entries: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = entries.concat();
    let total = u32::try_from(16 + body.len()).unwrap();
    let mut v = vec![0u8; 32];
    put32(&mut v, 0, 0x30);
    put32(&mut v, 4, 1);
    put32(&mut v, 8, record_size);
    v[12] = clusters_raw;
    put32(&mut v, 16, 16);
    put32(&mut v, 20, total);
    put32(&mut v, 24, total);
    put32(&mut v, 28, u32::from(any_sub_node(entries)));
    v.extend(body);
    v
}

/// An index record of `size` bytes (a multiple of 512) holding `entries`, with fix-ups applied as
/// on disk: the last two bytes of every 512-byte block hold [`INDX_USN`] and the originals sit in
/// the update sequence array at offset 40. The entries start at byte 64.
pub fn indx_record(vcn: u64, size: usize, entries: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = entries.concat();
    assert!(64 + body.len() <= size, "entries do not fit the record");
    let blocks = size / 512;
    let mut v = vec![0u8; size];
    v[..4].copy_from_slice(b"INDX");
    put16(&mut v, 4, 40);
    put16(&mut v, 6, u16::try_from(blocks + 1).unwrap());
    put64(&mut v, 8, 77);
    put64(&mut v, 16, vcn);
    put32(&mut v, 24, 40);
    put32(&mut v, 28, u32::try_from(40 + body.len()).unwrap());
    put32(&mut v, 32, u32::try_from(size - 24).unwrap());
    put32(&mut v, 36, u32::from(any_sub_node(entries)));
    v[64..64 + body.len()].copy_from_slice(&body);
    put16(&mut v, 40, INDX_USN);
    for block in 1..=blocks {
        let tail = block * 512 - 2;
        let orig = [v[tail], v[tail + 1]];
        v[40 + 2 * block..42 + 2 * block].copy_from_slice(&orig);
        put16(&mut v, tail, INDX_USN);
    }
    v
}

/// A non-resident attribute with a name (placed at byte 64, the run list after it).
pub fn nonresident_named(
    ty: u32,
    name: &str,
    runs: &[u8],
    last_vcn: u64,
    allocated: u64,
    real: u64,
    initialized: u64,
) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let runs_at = (64 + units.len() * 2).next_multiple_of(8);
    let mut a = vec![0u8; runs_at];
    put32(&mut a, 0, ty);
    a[8] = 1;
    a[9] = u8::try_from(units.len()).unwrap();
    put16(&mut a, 10, 64);
    put16(&mut a, 14, 2);
    put64(&mut a, 24, last_vcn);
    put16(&mut a, 32, u16::try_from(runs_at).unwrap());
    put64(&mut a, 40, allocated);
    put64(&mut a, 48, real);
    put64(&mut a, 56, initialized);
    for (i, u) in units.iter().enumerate() {
        put16(&mut a, 64 + i * 2, *u);
    }
    a.extend_from_slice(runs);
    pad8(&mut a);
    let len = a.len();
    put32(&mut a, 4, u32::try_from(len).unwrap());
    a
}

/// A directory file record: [`record`] with the directory flag (0x0002) set.
pub fn dir_record(attrs: &[Vec<u8>]) -> Vec<u8> {
    let mut r = record(attrs, true);
    r[22] |= 2;
    r
}

/// MFT record of the small, leaf-only directory in [`dir_image`].
pub const SMALL_DIR: u64 = 1;
/// MFT record of the branch directory (4,096-byte index records at VCN 0, 4 and 8) in [`dir_image`].
pub const BRANCH_DIR: u64 = 2;
/// MFT record of the directory with 512-byte index records, smaller than a cluster.
pub const SECTOR_DIR: u64 = 3;
/// MFT record of a plain file (not a directory).
pub const PLAIN_FILE: u64 = 4;

/// Names of [`SMALL_DIR`] in order.
pub const SMALL_NAMES: [&str; 3] = ["alpha", "beta", "gamma"];
/// Names of [`BRANCH_DIR`] in tree (in-order) order. "Zed" sits after "nnn" because the real
/// collation folds case: in binary order it would come first.
pub const BRANCH_NAMES: [&str; 10] = [
    "aaa", "bbb", "ccc", "ddd", "eee", "kkk", "mmm", "nnn", "Zed", "zzz",
];
/// Names of [`SECTOR_DIR`] in order.
pub const SECTOR_NAMES: [&str; 3] = ["aaa", "mmm", "zzz"];

/// The file reference [`dir_image`] gives to the entry called `name` in directory `dir`.
pub fn entry_reference(dir: u64, name: &str) -> u64 {
    let pos = match dir {
        SMALL_DIR => SMALL_NAMES.iter().position(|n| *n == name),
        BRANCH_DIR => BRANCH_NAMES.iter().position(|n| *n == name),
        _ => SECTOR_NAMES.iter().position(|n| *n == name),
    }
    .unwrap();
    (7 << 48) | (100 * dir + pos as u64)
}

fn dir_entry(dir: u64, name: &str, sub: Option<u64>) -> Vec<u8> {
    let key = file_name_key(dir, name);
    index_entry(entry_reference(dir, name), Some(&key), sub)
}

/// First cluster of the branch directory's allocation (12 clusters).
pub const BRANCH_ALLOC_LCN: usize = 32;
/// The cluster of the sector directory's allocation (1 cluster).
pub const SECTOR_ALLOC_LCN: usize = 48;

/// A second volume image with directories: the geometry and `$MFT` of [`image`], records 1 to 4
/// replaced. See [`SMALL_DIR`], [`BRANCH_DIR`], [`SECTOR_DIR`] and [`PLAIN_FILE`].
///
/// The branch directory's root has "ccc" (sub-node VCN 0), "mmm" (VCN 4) and a last entry (VCN 8);
/// the clusters are 1,024 bytes and the records 4,096, so a VCN counts clusters. The sector
/// directory's records are 512 bytes, in one cluster, at VCN 0 and 1: a VCN counts sectors.
pub fn dir_image() -> Vec<u8> {
    let mut v = image();
    let small_root = index_root_value(
        4096,
        4,
        &[
            dir_entry(SMALL_DIR, "alpha", None),
            dir_entry(SMALL_DIR, "beta", None),
            dir_entry(SMALL_DIR, "gamma", None),
            index_entry(0, None, None),
        ],
    );
    let b = BRANCH_DIR;
    let branch_root = index_root_value(
        4096,
        4,
        &[
            dir_entry(b, "ccc", Some(0)),
            dir_entry(b, "mmm", Some(4)),
            index_entry(0, None, Some(8)),
        ],
    );
    let sector_root = index_root_value(
        512,
        0xF7,
        &[
            dir_entry(SECTOR_DIR, "mmm", Some(0)),
            index_entry(0, None, Some(1)),
        ],
    );
    let recs = [
        dir_record(&[resident(0x90, "$I30", &small_root)]),
        dir_record(&[
            resident(0x90, "$I30", &branch_root),
            nonresident_named(
                0xA0,
                "$I30",
                &[0x11, 0x0C, 0x20, 0x00],
                11,
                12288,
                12288,
                12288,
            ),
        ]),
        dir_record(&[
            resident(0x90, "$I30", &sector_root),
            nonresident_named(0xA0, "$I30", &[0x11, 0x01, 0x30, 0x00], 0, 1024, 1024, 1024),
        ]),
        record(&[resident(0x80, "", b"plain")], true),
    ];
    for (i, r) in recs.iter().enumerate() {
        let at = MFT_LCN * CLUSTER + (1 + i) * 1024;
        v[at..at + 1024].copy_from_slice(r);
    }
    let nodes = [
        (
            0u64,
            vec![
                dir_entry(b, "aaa", None),
                dir_entry(b, "bbb", None),
                index_entry(0, None, None),
            ],
        ),
        (
            4,
            vec![
                dir_entry(b, "ddd", None),
                dir_entry(b, "eee", None),
                dir_entry(b, "kkk", None),
                index_entry(0, None, None),
            ],
        ),
        (
            8,
            vec![
                dir_entry(b, "nnn", None),
                dir_entry(b, "Zed", None),
                dir_entry(b, "zzz", None),
                index_entry(0, None, None),
            ],
        ),
    ];
    for (vcn, entries) in &nodes {
        let at = BRANCH_ALLOC_LCN * CLUSTER + usize::try_from(*vcn).unwrap() * CLUSTER;
        v[at..at + 4096].copy_from_slice(&indx_record(*vcn, 4096, entries));
    }
    let sector_nodes = [
        vec![
            dir_entry(SECTOR_DIR, "aaa", None),
            index_entry(0, None, None),
        ],
        vec![
            dir_entry(SECTOR_DIR, "zzz", None),
            index_entry(0, None, None),
        ],
    ];
    for (vcn, entries) in sector_nodes.iter().enumerate() {
        let at = SECTOR_ALLOC_LCN * CLUSTER + vcn * 512;
        v[at..at + 512].copy_from_slice(&indx_record(vcn as u64, 512, entries));
    }
    v
}

// ---- A file whose `$DATA` spills into an extension record (derived, not real) ----------------
//
// Built from `docs/sources.md` "`$ATTRIBUTE_LIST`" and the attribute header layout. Record 4 is the
// base record: a resident (or non-resident) `$ATTRIBUTE_LIST` and the first `$DATA` extent (VCN 0
// and 1, clusters 24 and 25, allocated 5,120, real and initialized 4,500). Record 5 is the
// extension record: the second extent (VCN 2 to 4, clusters 30 to 32) with its size fields zero.

/// The index of the base record of the list image.
pub const LIST_BASE: u64 = 4;
/// The index of the extension record of the list image.
pub const LIST_EXT: u64 = 5;
/// The real size of the stream split over the two extents.
pub const LIST_STREAM_SIZE: usize = 4500;
/// The attribute id of the first extent in the base record.
pub const BASE_EXTENT_ID: u16 = 2;
/// The attribute id of the second extent in the extension record.
pub const EXT_EXTENT_ID: u16 = 7;

/// A file reference: index in the low 48 bits, sequence in the high 16.
pub fn fileref(index: u64, sequence: u16) -> u64 {
    index | (u64::from(sequence) << 48)
}

/// One `$ATTRIBUTE_LIST` entry (name at offset 26, entry padded to 8).
pub fn list_entry(ty: u32, starting_vcn: u64, reference: u64, id: u16, name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    list_entry_units(ty, starting_vcn, reference, id, &units)
}

/// As [`list_entry`], with the name as UTF-16 code units.
pub fn list_entry_units(
    ty: u32,
    starting_vcn: u64,
    reference: u64,
    id: u16,
    units: &[u16],
) -> Vec<u8> {
    let len = (26 + units.len() * 2).next_multiple_of(8);
    let mut e = vec![0u8; len];
    put32(&mut e, 0, ty);
    put16(&mut e, 4, u16::try_from(len).unwrap());
    e[6] = u8::try_from(units.len()).unwrap();
    e[7] = 26;
    put64(&mut e, 8, starting_vcn);
    put64(&mut e, 16, reference);
    put16(&mut e, 24, id);
    for (i, u) in units.iter().enumerate() {
        put16(&mut e, 26 + i * 2, *u);
    }
    e
}

/// A non-resident unnamed attribute extent with its own first VCN and attribute id.
pub fn extent(
    ty: u32,
    id: u16,
    first_vcn: u64,
    last_vcn: u64,
    runs: &[u8],
    sizes: (u64, u64, u64),
) -> Vec<u8> {
    let (allocated, real, initialized) = sizes;
    let mut a = nonresident(ty, runs, last_vcn, allocated, real, initialized);
    put16(&mut a, 14, id);
    put64(&mut a, 16, first_vcn);
    a
}

/// `record` with the sequence number and the base record reference set, as for an extension record.
pub fn record_ext(attrs: &[Vec<u8>], in_use: bool, sequence: u16, base: u64) -> Vec<u8> {
    let mut b = record(attrs, in_use);
    put16(&mut b, 16, sequence);
    put64(&mut b, 32, base);
    b
}

/// What differs between list images; `ListCfg::default()` is the good one.
pub struct ListCfg {
    /// The list value, instead of the two entries built from the other fields.
    pub list_value: Option<Vec<u8>>,
    /// The sequence the list entry for the extension record carries.
    pub ext_ref_seq: u16,
    /// The base record reference stored in the extension record.
    pub ext_base: u64,
    /// First and last VCN of the extension record's extent (runs cover that many clusters).
    pub ext_vcns: (u64, u64),
    /// The starting VCN the list entry for the extension record carries (default: the first VCN).
    pub entry_vcn: Option<u64>,
    /// The attribute id the list entry for the extension record carries.
    pub entry_ext_id: u16,
    /// Whether the extension record is in use.
    pub ext_in_use: bool,
    /// Whether the extension record carries an `$ATTRIBUTE_LIST` of its own (naming both records).
    pub ext_own_list: bool,
    /// Keep the list in a cluster (40) instead of the base record.
    pub list_nonresident: bool,
    /// Records written over the MFT after the above: (index, 1,024 bytes).
    pub extra: Vec<(usize, Vec<u8>)>,
}

impl Default for ListCfg {
    fn default() -> Self {
        Self {
            list_value: None,
            ext_ref_seq: 1,
            ext_base: fileref(LIST_BASE, 1),
            ext_vcns: (2, 4),
            entry_vcn: None,
            entry_ext_id: EXT_EXTENT_ID,
            ext_in_use: true,
            ext_own_list: false,
            list_nonresident: false,
            extra: Vec::new(),
        }
    }
}

impl ListCfg {
    /// The list value this configuration implies.
    pub fn value(&self) -> Vec<u8> {
        if let Some(v) = &self.list_value {
            return v.clone();
        }
        let mut v = list_entry(0x80, 0, fileref(LIST_BASE, 1), BASE_EXTENT_ID, "");
        v.extend(list_entry(
            0x80,
            self.entry_vcn.unwrap_or(self.ext_vcns.0),
            fileref(LIST_EXT, self.ext_ref_seq),
            self.entry_ext_id,
            "",
        ));
        v
    }
}

/// The volume image with a split stream: `image()` plus records 4 and 5 (and cluster 40).
pub fn list_image(cfg: &ListCfg) -> Vec<u8> {
    let mut v = image();
    let value = cfg.value();
    // A list too big for the record goes to clusters from 40 on, whatever `list_nonresident` says.
    let list_attr = if cfg.list_nonresident || value.len() > 600 {
        let len = u64::try_from(value.len()).unwrap();
        let clusters = value.len().div_ceil(CLUSTER);
        let at = 40 * CLUSTER;
        v[at..at + value.len()].copy_from_slice(&value);
        let runs = [0x11, u8::try_from(clusters).unwrap(), 0x28, 0x00];
        let allocated = u64::try_from(clusters * CLUSTER).unwrap();
        nonresident(0x20, &runs, clusters as u64 - 1, allocated, len, len)
    } else {
        resident(0x20, "", &value)
    };
    let base = record_ext(
        &[
            list_attr,
            extent(
                0x80,
                BASE_EXTENT_ID,
                0,
                1,
                &[0x11, 0x02, 0x18, 0x00],
                (5120, u64::try_from(LIST_STREAM_SIZE).unwrap(), 4500),
            ),
        ],
        true,
        1,
        0,
    );
    let (first, last) = cfg.ext_vcns;
    let mut ext_attrs = vec![extent(
        0x80,
        EXT_EXTENT_ID,
        first,
        last,
        &[0x11, u8::try_from(last - first + 1).unwrap(), 0x1E, 0x00],
        (0, 0, 0),
    )];
    if cfg.ext_own_list {
        let mut own = list_entry(0x80, 0, fileref(LIST_BASE, 1), BASE_EXTENT_ID, "");
        own.extend(list_entry(
            0x80,
            first,
            fileref(LIST_EXT, 1),
            EXT_EXTENT_ID,
            "",
        ));
        ext_attrs.insert(0, resident(0x20, "", &own));
    }
    let ext = record_ext(&ext_attrs, cfg.ext_in_use, 1, cfg.ext_base);
    let mut recs = vec![(4usize, base), (5usize, ext)];
    recs.extend(cfg.extra.iter().cloned());
    for (i, r) in recs {
        let at = MFT_LCN * CLUSTER + i * 1024;
        v[at..at + 1024].copy_from_slice(&r);
    }
    for lcn in [24usize, 25, 30, 31, 32] {
        for i in 0..CLUSTER {
            v[lcn * CLUSTER + i] = pattern(lcn, i);
        }
    }
    v
}

/// The content of the split stream in `img`: clusters 24, 25, 30, 31, 32, cut to the real size.
pub fn expected_list_stream(img: &[u8]) -> Vec<u8> {
    let mut e = Vec::new();
    for lcn in [24usize, 25, 30, 31, 32] {
        e.extend_from_slice(&img[lcn * CLUSTER..(lcn + 1) * CLUSTER]);
    }
    e.truncate(LIST_STREAM_SIZE);
    e
}
