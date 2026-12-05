//! Derived images for the compressed-stream, mirror and volume-flag tests. **Derived, not real**:
//! every byte is laid out by hand from `docs/sources.md` (secondary documents); only the LZNT1
//! bytes in [`SPEC_COMPRESSED`] come from a normative source ([MS-XCA] 3.3). The builders only add
//! to `tests/common`; no byte of an existing image changes.
//!
//! Geometry of [`compressed_image`]: the `tests/common` volume (1,024-byte clusters, 1,024-byte
//! records) with record 4 holding a compressed `$DATA` of four units of four clusters (unit field
//! 2): unit 0 is two stored clusters at LCN 60 plus two sparse ones, unit 1 is four stored clusters
//! at LCN 70, unit 2 is sparse, unit 3 is one stored cluster at LCN 80 plus three sparse ones.
#![allow(dead_code)]

use crate::common;

pub const UNIT_BYTES: usize = 4096;
pub const COMPRESSED_RECORD: u64 = 4;
pub const VOLUME_RECORD: usize = 3;

/// [MS-XCA] 3.3, the 59-byte compressed output (one LZNT1 chunk).
pub const SPEC_COMPRESSED: [u8; 59] = [
    0x38, 0xb0, 0x88, 0x46, 0x23, 0x20, 0x00, 0x20, 0x47, 0x20, 0x41, 0x00, 0x10, 0xa2, 0x47, 0x01,
    0xa0, 0x45, 0x20, 0x44, 0x00, 0x08, 0x45, 0x01, 0x50, 0x79, 0x00, 0xc0, 0x45, 0x20, 0x05, 0x24,
    0x13, 0x88, 0x05, 0xb4, 0x02, 0x4a, 0x44, 0xef, 0x03, 0x58, 0x02, 0x8c, 0x09, 0x16, 0x01, 0x48,
    0x45, 0x00, 0xbe, 0x00, 0x9e, 0x00, 0x04, 0x01, 0x18, 0x90, 0x00,
];

/// [MS-XCA] 3.3, the 142-byte string [`SPEC_COMPRESSED`] expands to (terminal NUL included).
pub fn spec_plain() -> Vec<u8> {
    let text = "F# F# G A A G F# E D D E F# F# E E F# F# G A A G F# E D D E F# E D D E E F# D E F# G \
                F# D E F# G F# E D E A F# F# G A A G F# E D D E F# E D D";
    let mut v = text.as_bytes().to_vec();
    v.push(0);
    v
}

/// A chunk with the compressed bit clear: header `0x3000 | (len - 1)`, then `body` stored as is.
pub fn stored_chunk(body: &[u8]) -> Vec<u8> {
    let header = 0x3000u16 | u16::try_from(body.len() - 1).unwrap();
    let mut v = header.to_le_bytes().to_vec();
    v.extend_from_slice(body);
    v
}

/// A compressed chunk that decodes to 4,096 copies of `b`: a literal, then one match of length
/// 4,095 and displacement 1 (at U = 1 the displacement field is 4 bits wide and the length field 12;
/// stored length 4,095 - 3 = 0xFFC, stored displacement 0, so the word is 0x0FFC).
pub fn fill_chunk(b: u8) -> Vec<u8> {
    // Flag byte 0b10: element 0 a literal, element 1 a word. Body 4 bytes, so the size field is 3.
    vec![0x03, 0xB0, 0x02, b, 0xFC, 0x0F]
}

/// What differs between compressed images; `CompCfg::default()` is the good one.
pub struct CompCfg {
    /// The compressed flag word of the attribute (offset 12).
    pub flags: u16,
    /// The compression unit field (offset 34).
    pub unit_field: u16,
    /// Run list bytes, instead of the layout in the module documentation.
    pub runs: Option<Vec<u8>>,
    /// Last VCN, allocated, real and initialized size.
    pub last_vcn: u64,
    pub allocated: u64,
    pub real: u64,
    pub initialized: u64,
    /// Stored bytes of unit 0 (written at LCN 60, two clusters).
    pub unit0: Vec<u8>,
    /// Stored bytes of unit 3 (written at LCN 80, one cluster).
    pub unit3: Vec<u8>,
}

impl Default for CompCfg {
    fn default() -> Self {
        Self {
            flags: 0x0001,
            unit_field: 2,
            runs: None,
            last_vcn: 15,
            allocated: 16384,
            real: 16384,
            initialized: 16384,
            unit0: SPEC_COMPRESSED.to_vec(),
            unit3: stored_chunk(&unit3_plain()),
        }
    }
}

/// The 300 bytes unit 3 stores in one uncompressed-flag chunk.
pub fn unit3_plain() -> Vec<u8> {
    (0..300u32)
        .map(|i| u8::try_from((i * 7 + 3) % 253).unwrap())
        .collect()
}

fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

/// The default run list: see the module documentation.
pub fn default_runs() -> Vec<u8> {
    vec![
        0x11, 0x02, 60, // 2 clusters at LCN 60
        0x01, 0x02, // 2 sparse
        0x11, 0x04, 10, // 4 clusters at LCN 70
        0x01, 0x04, // 4 sparse
        0x11, 0x01, 10, // 1 cluster at LCN 80
        0x01, 0x03, // 3 sparse
        0x00,
    ]
}

/// A compressed non-resident `$DATA` attribute: [`common::nonresident`] with the flag and unit
/// fields set and the run list at offset 72, after the total allocated size (zero here).
pub fn compressed_attribute(cfg: &CompCfg) -> Vec<u8> {
    let runs = cfg.runs.clone().unwrap_or_else(default_runs);
    let mut padded = vec![0u8; 8];
    padded.extend_from_slice(&runs);
    let mut a = common::nonresident(
        0x80,
        &padded,
        cfg.last_vcn,
        cfg.allocated,
        cfg.real,
        cfg.initialized,
    );
    put16(&mut a, 12, cfg.flags);
    put16(&mut a, 32, 72);
    put16(&mut a, 34, cfg.unit_field);
    a
}

/// `common::image()` plus record 4: a compressed stream described by `cfg`.
pub fn compressed_image(cfg: &CompCfg) -> Vec<u8> {
    let mut v = common::image();
    let rec = common::record(&[compressed_attribute(cfg)], true);
    let at = common::MFT_LCN * common::CLUSTER + 4 * 1024;
    v[at..at + 1024].copy_from_slice(&rec);
    let c = common::CLUSTER;
    v[60 * c..60 * c + cfg.unit0.len()].copy_from_slice(&cfg.unit0);
    for lcn in 70..74usize {
        for i in 0..c {
            v[lcn * c + i] = common::pattern(lcn, i);
        }
    }
    v[80 * c..80 * c + cfg.unit3.len()].copy_from_slice(&cfg.unit3);
    v
}

/// The stream a good [`compressed_image`] must read as (16,384 bytes).
pub fn expected_compressed(img: &[u8]) -> Vec<u8> {
    let c = common::CLUSTER;
    let mut e = vec![0u8; 4 * UNIT_BYTES];
    let plain = spec_plain();
    e[..plain.len()].copy_from_slice(&plain);
    e[UNIT_BYTES..2 * UNIT_BYTES].copy_from_slice(&img[70 * c..74 * c]);
    let tail = unit3_plain();
    e[3 * UNIT_BYTES..3 * UNIT_BYTES + tail.len()].copy_from_slice(&tail);
    e
}

/// The mirror cluster [`mirror_image`] uses (the boot sector of `common::image()` says 3, which
/// overlaps its own `$MFT`).
pub const MIRROR_LCN: usize = 60;

/// `common::image()` with the boot sector's mirror cluster moved to [`MIRROR_LCN`] and records 0 to
/// 3 of the MFT copied there.
pub fn mirror_image() -> Vec<u8> {
    let mut v = common::image();
    v[56..64].copy_from_slice(&(MIRROR_LCN as u64).to_le_bytes());
    let src = common::MFT_LCN * common::CLUSTER;
    let dst = MIRROR_LCN * common::CLUSTER;
    let copy = v[src..src + 4 * 1024].to_vec();
    v[dst..dst + 4 * 1024].copy_from_slice(&copy);
    v
}

/// A `$VOLUME_INFORMATION` value: 8 unknown bytes, major, minor, flags.
pub fn volume_information(major: u8, minor: u8, flags: u16) -> Vec<u8> {
    let mut v = vec![0u8; 12];
    v[8] = major;
    v[9] = minor;
    v[10..12].copy_from_slice(&flags.to_le_bytes());
    v
}

/// `common::image()` with record 3 replaced by one holding `attrs`.
pub fn image_with_volume_record(attrs: &[Vec<u8>]) -> Vec<u8> {
    let mut v = common::image();
    let rec = common::record(attrs, true);
    let at = common::MFT_LCN * common::CLUSTER + VOLUME_RECORD * 1024;
    v[at..at + 1024].copy_from_slice(&rec);
    v
}

// ---- A 4Kn directory image (derived, not real) -------------------------------------------------

/// Cluster size of [`wide_dir_image`]: 4,096-byte sectors, two per cluster.
pub const WIDE_CLUSTER: usize = 8192;
/// The directory of [`wide_dir_image`]: record 1, index records of 4,096 bytes (smaller than the
/// cluster) at VCN 0 and VCN 8, which are byte 0 and byte 4,096 of its one-cluster allocation when a
/// VCN counts 512 bytes and byte 0 and byte 32,768 (outside the allocation) when it counts the
/// volume's 4,096-byte sectors.
pub const WIDE_DIR: u64 = 1;
/// Names of [`WIDE_DIR`] in order.
pub const WIDE_NAMES: [&str; 3] = ["aaa", "mmm", "zzz"];

fn wide_entry(name: &str, sub: Option<u64>) -> Vec<u8> {
    let key = common::file_name_key(WIDE_DIR, name);
    let reference = (3u64 << 48) | 0x32;
    common::index_entry(reference, Some(&key), sub)
}

/// A volume with 4,096-byte sectors and 8,192-byte clusters (eight of them), 1,024-byte records,
/// the `$MFT` in cluster 1 and the directory [`WIDE_DIR`] with its allocation in cluster 2.
pub fn wide_dir_image() -> Vec<u8> {
    let mut v = vec![0u8; 8 * WIDE_CLUSTER];
    v[0..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
    v[3..11].copy_from_slice(b"NTFS    ");
    put16(&mut v, 11, 4096);
    v[13] = 2;
    v[40..48].copy_from_slice(&16u64.to_le_bytes());
    v[48..56].copy_from_slice(&1u64.to_le_bytes());
    v[56..64].copy_from_slice(&7u64.to_le_bytes());
    v[64] = 0xF6;
    v[68] = 1;
    v[510] = 0x55;
    v[511] = 0xAA;
    let root = common::index_root_value(
        4096,
        0xF4,
        &[
            wide_entry("mmm", Some(0)),
            common::index_entry(0, None, Some(8)),
        ],
    );
    let records = [
        common::record(
            &[common::nonresident(
                0x80,
                &[0x11, 0x01, 0x01, 0x00],
                0,
                8192,
                8192,
                8192,
            )],
            true,
        ),
        common::dir_record(&[
            common::resident(0x90, "$I30", &root),
            common::nonresident_named(0xA0, "$I30", &[0x11, 0x01, 0x02, 0x00], 0, 8192, 8192, 8192),
        ]),
    ];
    for (i, r) in records.iter().enumerate() {
        let at = WIDE_CLUSTER + i * 1024;
        v[at..at + 1024].copy_from_slice(r);
    }
    let first = common::indx_record(
        0,
        4096,
        &[wide_entry("aaa", None), common::index_entry(0, None, None)],
    );
    let second = common::indx_record(
        8,
        4096,
        &[wide_entry("zzz", None), common::index_entry(0, None, None)],
    );
    let at = 2 * WIDE_CLUSTER;
    v[at..at + 4096].copy_from_slice(&first);
    v[at + 4096..at + 8192].copy_from_slice(&second);
    v
}
