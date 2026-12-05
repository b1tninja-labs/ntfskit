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
