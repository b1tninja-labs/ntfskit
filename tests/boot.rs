//! Tests for `ntfskit::boot` (rows `ntfs.boot.bpb` and `ntfs.boot.recordsize`).
//!
//! Every vector here is **derived by hand from the layout in `docs/sources.md`** ("Boot sector",
//! secondary documents LIBFSNTFS 4 and FLATCAP `files/boot.html`). None is taken from a real
//! volume, so none of these tests shows that the layout is right, only that the code follows it.

use ntfskit::Error;
use ntfskit::boot::{BootSector, MAX_RECORD_SIZE};

/// A boot sector builder: 512-byte sectors, 4 KiB clusters, a 1 MiB volume (2,048 sectors, 256
/// clusters), MFT at cluster 4, mirror at cluster 128, 1,024-byte file records (`0xF6`) and one
/// cluster per index record.
struct Sector(Vec<u8>);

impl Sector {
    fn new() -> Self {
        let mut s = Self(vec![0u8; 512]);
        s.0[0..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
        s.0[3..11].copy_from_slice(b"NTFS    ");
        s.bps(512).spc(8).total(2048).mft(4).mirror(128);
        s.0[64] = 0xF6;
        s.0[68] = 1;
        s.0[72..80].copy_from_slice(&0x0123_4567_89AB_CDEFu64.to_le_bytes());
        s.0[510] = 0x55;
        s.0[511] = 0xAA;
        s
    }
    fn bps(&mut self, v: u16) -> &mut Self {
        self.0[11..13].copy_from_slice(&v.to_le_bytes());
        self
    }
    fn spc(&mut self, v: u8) -> &mut Self {
        self.0[13] = v;
        self
    }
    fn total(&mut self, v: u64) -> &mut Self {
        self.0[40..48].copy_from_slice(&v.to_le_bytes());
        self
    }
    fn mft(&mut self, v: u64) -> &mut Self {
        self.0[48..56].copy_from_slice(&v.to_le_bytes());
        self
    }
    fn mirror(&mut self, v: u64) -> &mut Self {
        self.0[56..64].copy_from_slice(&v.to_le_bytes());
        self
    }
    fn rec(&mut self, v: u8) -> &mut Self {
        self.0[64] = v;
        self
    }
    fn idx(&mut self, v: u8) -> &mut Self {
        self.0[68] = v;
        self
    }
    fn parse(&self) -> Result<BootSector, Error> {
        BootSector::parse(&self.0)
    }
}

#[test]
fn signature_and_geometry_are_read() {
    let s = Sector::new();
    let b = s.parse().unwrap();
    assert_eq!(b.bytes_per_sector(), 512);
    assert_eq!(b.sectors_per_cluster(), 8);
    assert_eq!(b.cluster_size(), 4096);
    assert_eq!(b.total_sectors(), 2048);
    assert_eq!(b.volume_size(), 1 << 20);
    assert_eq!(b.mft_lcn(), 4);
    assert_eq!(b.mft_mirror_lcn(), 128);
    assert_eq!(b.mft_offset(), 4 * 4096);
    assert_eq!(b.mft_mirror_offset(), 128 * 4096);
    assert_eq!(b.mft_record_size(), 1024);
    assert_eq!(b.index_record_size(), 4096);
    assert_eq!(b.serial(), 0x0123_4567_89AB_CDEF);

    // `read` takes the same bytes from a source at least as long as the volume (a longer one is
    // the normal case: the backup boot sector follows the declared sectors).
    let mut image = s.0.clone();
    image.resize((1 << 20) + 512, 0);
    assert_eq!(BootSector::read(&image[..]), Ok(b));
    // The jump bytes are not checked (unverified, so not enforced).
    let mut odd = Sector::new();
    odd.0[0..3].copy_from_slice(&[0, 0, 0]);
    assert_eq!(odd.parse(), Ok(b));
}

#[test]
fn bad_signature_is_refused() {
    let mut s = Sector::new();
    s.0[511] = 0;
    assert_eq!(s.parse(), Err(Error::Invalid("boot sector signature")));
    let mut s = Sector::new();
    s.0[510] = 0xAA;
    s.0[511] = 0x55;
    assert_eq!(s.parse(), Err(Error::Invalid("boot sector signature")));
    let mut s = Sector::new();
    s.0[3..11].copy_from_slice(b"MSDOS5.0");
    assert_eq!(s.parse(), Err(Error::Invalid("boot sector OEM id")));
    let s = Sector::new();
    assert_eq!(BootSector::parse(&s.0[..511]), Err(Error::Truncated));
    assert_eq!(BootSector::read(&s.0[..511]), Err(Error::Truncated));
}

#[test]
fn cluster_size_bounds_are_enforced() {
    for bad in [0u16, 128, 255, 300, 512 + 1, 8192, 0x8000] {
        let mut s = Sector::new();
        s.bps(bad);
        assert_eq!(s.parse(), Err(Error::Invalid("bytes per sector")), "{bad}");
    }
    for bad in [0u8, 3, 6, 100, 129, 192, 255] {
        let mut s = Sector::new();
        s.spc(bad);
        assert_eq!(
            s.parse(),
            Err(Error::Invalid("sectors per cluster")),
            "{bad}"
        );
    }
    // Both ends of the accepted range: 256-byte sectors with 1 per cluster, and 4,096 with 128.
    let mut s = Sector::new();
    s.bps(256)
        .spc(1)
        .total(1 << 16)
        .mft(2)
        .mirror(100)
        .rec(2)
        .idx(2);
    assert_eq!(s.parse().unwrap().cluster_size(), 256);
    let mut s = Sector::new();
    s.bps(4096)
        .spc(128)
        .total(1 << 20)
        .mft(1)
        .mirror(2)
        .rec(0xF4)
        .idx(0xF4);
    let b = s.parse().unwrap();
    assert_eq!(b.cluster_size(), 512 * 1024);
    assert_eq!(b.mft_record_size(), 4096);
    // A zero total is refused, and so is one whose byte count overflows.
    let mut s = Sector::new();
    s.total(0);
    assert_eq!(s.parse(), Err(Error::Invalid("total sectors")));
    let mut s = Sector::new();
    s.total(u64::MAX);
    assert_eq!(s.parse(), Err(Error::Invalid("total sectors")));
}

#[test]
fn mft_outside_volume_is_refused() {
    let outside = Error::Corrupt("MFT outside the volume");
    // Declared volume is 256 clusters; cluster 255 has room for 1,024 bytes, cluster 256 none.
    let mut s = Sector::new();
    s.mft(255);
    assert!(s.parse().is_ok());
    s.mft(256);
    assert_eq!(s.parse(), Err(outside));
    // lcn * cluster size overflows u64; so does reaching the end with the record size added.
    let mut s = Sector::new();
    s.mft(u64::MAX);
    assert_eq!(s.parse(), Err(outside));
    let mut s = Sector::new();
    s.mft(u64::MAX / 4096);
    assert_eq!(s.parse(), Err(outside));
    // The mirror is held to the same rule.
    let mut s = Sector::new();
    s.mirror(256);
    assert_eq!(s.parse(), Err(outside));
    // Cluster 0 is the boot sector itself.
    let mut s = Sector::new();
    s.mft(0);
    assert_eq!(s.parse(), Err(Error::Invalid("MFT cluster number")));
    let mut s = Sector::new();
    s.mirror(0);
    assert_eq!(s.parse(), Err(Error::Invalid("MFT cluster number")));
    // A source shorter than the declared volume is refused by `read`, not by `parse`.
    let good = Sector::new();
    let mut image = good.0.clone();
    image.resize((1 << 20) - 1, 0);
    assert_eq!(BootSector::read(&image[..]), Err(Error::Truncated));
    image.resize(1 << 20, 0);
    assert!(BootSector::read(&image[..]).is_ok());
}

#[test]
fn negative_size_byte_is_a_power_of_two() {
    // 0xF6 is -10: 2^10 = 1,024 (FLATCAP's example); 0xF4 is 4,096; 0xF7 is 512; 0xF0 is 64 KiB.
    for (byte, size) in [(0xF7u8, 512u32), (0xF6, 1024), (0xF4, 4096), (0xF0, 65536)] {
        let mut s = Sector::new();
        s.rec(byte).idx(byte);
        let b = s.parse().unwrap();
        assert_eq!(b.mft_record_size(), size, "{byte:#x}");
        assert_eq!(b.index_record_size(), size, "{byte:#x}");
    }
    assert_eq!(MAX_RECORD_SIZE, 65536);
}

#[test]
fn positive_size_byte_is_clusters() {
    // 4,096-byte clusters: 1 cluster is 4,096 and 2 clusters 8,192.
    let mut s = Sector::new();
    s.rec(1).idx(2);
    let b = s.parse().unwrap();
    assert_eq!(b.mft_record_size(), 4096);
    assert_eq!(b.index_record_size(), 8192);
    // 512-byte clusters, 2 clusters: 1,024 bytes, so the count is not a byte count.
    let mut s = Sector::new();
    s.spc(1).rec(2).idx(1);
    let b = s.parse().unwrap();
    assert_eq!(b.mft_record_size(), 1024);
    assert_eq!(b.index_record_size(), 512);
}

#[test]
fn invalid_sizes_are_refused() {
    // Zero clusters.
    let mut s = Sector::new();
    s.rec(0);
    assert_eq!(s.parse(), Err(Error::Invalid("record size")));
    let mut s = Sector::new();
    s.idx(0);
    assert_eq!(s.parse(), Err(Error::Invalid("record size")));
    // 3 clusters of 4,096 is not a power of two.
    let mut s = Sector::new();
    s.rec(3);
    assert_eq!(s.parse(), Err(Error::Invalid("record size")));
    // 0xF8 is 2^8 = 256 and 0xFF is 2^1 = 2 bytes: both below the 512-byte floor.
    for byte in [0xF8u8, 0xFF] {
        let mut s = Sector::new();
        s.rec(byte);
        assert_eq!(s.parse(), Err(Error::Invalid("record size")), "{byte:#x}");
    }
    // 2^17, 2^32 and 2^128 bytes are over the cap.
    for byte in [0xEFu8, 0xE0, 0x80] {
        let mut s = Sector::new();
        s.rec(byte);
        assert_eq!(s.parse(), Err(Error::Limit("record size")), "{byte:#x}");
    }
    // Two 64 KiB clusters is a power of two (128 KiB) but over the cap.
    let mut s = Sector::new();
    s.spc(128).total(1 << 16).rec(2);
    assert_eq!(s.parse(), Err(Error::Limit("record size")));
    // The index record size is held to the same rules.
    let mut s = Sector::new();
    s.idx(0xF8);
    assert_eq!(s.parse(), Err(Error::Invalid("record size")));
    // A record that is valid but does not fit in the volume after the MFT start is refused.
    let mut s = Sector::new();
    s.total(8).mft(1).mirror(1).rec(2);
    assert_eq!(s.parse(), Err(Error::Corrupt("MFT outside the volume")));
}

#[test]
fn four_kib_record_is_accepted() {
    // MS-FSCC 1.1 says a file record segment is always 1,024 bytes; the volume says 4,096 and the
    // volume wins, both as a clusters count (1 x 4,096) and as a negative byte (0xF4).
    for byte in [1u8, 0xF4] {
        let mut s = Sector::new();
        s.rec(byte);
        assert_eq!(s.parse().unwrap().mft_record_size(), 4096, "{byte:#x}");
    }
}
