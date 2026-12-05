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
