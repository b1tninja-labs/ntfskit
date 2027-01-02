//! A small VHDX holding a GPT disk, for the `image` feature's tests.
//!
//! **Derived, not real.** Nothing here is stated from memory:
//!
//! - the VHDX writer is the default layout of `ImageBuilder` in `vhdkit` (`tests/common/mod.rs`,
//!   Apache-2.0, same owner), cut down to a non-differencing image with 512- or 4,096-byte logical
//!   sectors;
//!   its layouts are those of `vhdkit/docs/sources.md`;
//! - the protective MBR and the GPT header are `protective_mbr` and `gpt_header_block` of
//!   `diskkit` (`tests/common/mod.rs`), and the entry is `entry_bytes` of `diskkit`
//!   (`tests/gpt.rs`), both Apache-2.0, same owner; their layouts are those of
//!   `diskkit/docs/sources.md`. The two CRC fields, which `diskkit`'s builder leaves zero, are
//!   filled with `diskkit::crc::crc32` as that file describes them;
//! - with 4,096-byte blocks every LBA, the protective MBR's included, counts 4,096-byte blocks and
//!   the entry array takes four of them (`diskkit/docs/sources.md`, "4096-byte logical blocks").

use vhdkit::Guid;
use vhdkit::crc32c::checksum;

const MB: usize = 1 << 20;
/// The VHDX payload block size.
const BLOCK: usize = MB;
/// The size of the virtual disk.
const DISK: usize = 4 * MB;
/// The logical sector size of the functions without a `_sized` suffix.
const SECTOR: usize = 512;
/// The entry array: 128 entries of 128 bytes.
const ARRAY: usize = 128 * 128;
/// The BAT state of a block that is fully present.
const FULLY_PRESENT: u64 = 6;

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

fn seal(b: &mut [u8], checksum_at: usize) {
    b[checksum_at..checksum_at + 4].fill(0);
    let crc = checksum(b);
    put32(b, checksum_at, crc);
}

/// One used GPT entry: its first LBA, its length in sectors and the bytes at its start.
pub struct Part {
    pub slot: usize,
    pub first_lba: u64,
    pub sectors: u64,
    pub content: Vec<u8>,
}

/// The raw bytes of a 4 MiB GPT disk with 512-byte logical blocks holding `parts`.
pub fn gpt_disk(parts: &[Part]) -> Vec<u8> {
    gpt_disk_sized(parts, SECTOR)
}

/// As [`gpt_disk`], with logical blocks of `sector` bytes: the LBAs and lengths of `parts` count
/// those blocks.
pub fn gpt_disk_sized(parts: &[Part], sector: usize) -> Vec<u8> {
    let total = (DISK / sector) as u64;
    let array_blocks = (ARRAY / sector) as u64;
    let mut d = vec![0u8; DISK];

    // Protective MBR: one 0xEE record from LBA 1 over the rest of the disk.
    d[446 + 4] = 0xEE;
    d[446 + 1..446 + 4].copy_from_slice(&[0x00, 0x02, 0x00]);
    d[446 + 5..446 + 8].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    put32(&mut d, 446 + 8, 1);
    put32(&mut d, 446 + 12, u32::try_from(total - 1).unwrap());
    d[510] = 0x55;
    d[511] = 0xAA;

    // The entry array at LBA 2.
    let mut array = vec![0u8; ARRAY];
    for p in parts {
        let e = &mut array[p.slot * 128..(p.slot + 1) * 128];
        // The ESP type GUID; the CLI does not look at the type, only at "used or not".
        e[..16].copy_from_slice(&[
            0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E,
            0xC9, 0x3B,
        ]);
        e[16..32].fill(u8::try_from(p.slot + 1).unwrap());
        put64(e, 32, p.first_lba);
        put64(e, 40, p.first_lba + p.sectors - 1);
        assert!(p.content.len() as u64 <= p.sectors * sector as u64);
        let at = usize::try_from(p.first_lba).unwrap() * sector;
        d[at..at + p.content.len()].copy_from_slice(&p.content);
    }
    d[2 * sector..2 * sector + array.len()].copy_from_slice(&array);

    let h = &mut d[sector..2 * sector];
    h[0..8].copy_from_slice(b"EFI PART");
    put32(h, 8, 0x0001_0000);
    put32(h, 12, 92);
    put64(h, 24, 1);
    put64(h, 32, total - 1);
    put64(h, 40, 2 + array_blocks);
    put64(h, 48, total - 2 - array_blocks);
    for (i, x) in h[56..72].iter_mut().enumerate() {
        *x = 0xA0 + u8::try_from(i).unwrap();
    }
    put64(h, 72, 2);
    put32(h, 80, 128);
    put32(h, 84, 128);
    put32(h, 88, diskkit::crc::crc32(&array));
    let crc = diskkit::crc::crc32(&h[..92]);
    put32(h, 16, crc);
    d
}

/// Add a backup GPT to a disk from [`gpt_disk`]: the header in the last block with `MyLBA` and
/// `AlternateLBA` swapped, and a copy of the entry array at `array_lba`, with `LastUsableLBA` the
/// block before it (`diskkit/docs/sources.md`, "GPT" and "Real-image check").
pub fn add_backup_gpt(d: &mut [u8], array_lba: u64) {
    add_backup_gpt_sized(d, array_lba, SECTOR);
}

/// [`add_backup_gpt`] for a disk from [`gpt_disk_sized`].
pub fn add_backup_gpt_sized(d: &mut [u8], array_lba: u64, sector: usize) {
    let last = (DISK / sector) as u64 - 1;
    let at = usize::try_from(array_lba).unwrap() * sector;
    assert!(at + ARRAY <= DISK - sector);
    d.copy_within(2 * sector..2 * sector + ARRAY, at);
    d.copy_within(sector..2 * sector, DISK - sector);
    let h = &mut d[DISK - sector..];
    put64(h, 24, last);
    put64(h, 32, 1);
    put64(h, 48, array_lba - 1);
    put64(h, 72, array_lba);
    seal_gpt_header(h);
}

/// Set `AlternateLBA` of the backup header and recompute its CRC.
pub fn set_backup_alternate_lba(d: &mut [u8], lba: u64) {
    let h = &mut d[DISK - SECTOR..];
    put64(h, 32, lba);
    seal_gpt_header(h);
}

/// Set the first and last LBA of the primary array's entry in `slot` and recompute both CRCs.
pub fn set_entry_lbas(d: &mut [u8], slot: usize, first: u64, last: u64) {
    let e = 2 * SECTOR + slot * 128;
    put64(d, e + 32, first);
    put64(d, e + 40, last);
    let crc = diskkit::crc::crc32(&d[2 * SECTOR..2 * SECTOR + 128 * 128]);
    let h = &mut d[SECTOR..2 * SECTOR];
    put32(h, 88, crc);
    seal_gpt_header(h);
}

/// Set the OS type of the MBR's first record (0xEE is the protective one).
pub fn set_mbr_type(d: &mut [u8], os_type: u8) {
    d[446 + 4] = os_type;
}

fn seal_gpt_header(h: &mut [u8]) {
    put32(h, 16, 0);
    let crc = diskkit::crc::crc32(&h[..92]);
    put32(h, 16, crc);
}

/// Wrap `disk` in a VHDX. Every block with a non-zero byte is present; the blocks are stored in
/// the file in reverse order, so a read that skips the block table gets the wrong bytes.
/// A block listed in `lost` is marked present at a file offset past the end of the file.
pub fn vhdx(disk: &[u8], lost: &[usize]) -> Vec<u8> {
    vhdx_sized(disk, lost, SECTOR)
}

/// As [`vhdx`], with `sector` as the logical sector size the metadata states. The block table is
/// the same for both sizes: the disk has fewer blocks than either chunk ratio.
pub fn vhdx_sized(disk: &[u8], lost: &[usize], sector: usize) -> Vec<u8> {
    assert_eq!(disk.len(), DISK);
    // Header section 1 MB, BAT 1 MB, metadata region 1 MB, then payload.
    let mut img = vec![0u8; 3 * MB];
    img[0..8].copy_from_slice(b"vhdxfile");

    for (at, sequence) in [(65536, 1), (131_072, 2)] {
        let mut h = [0u8; 4096];
        h[0..4].copy_from_slice(b"head");
        put64(&mut h, 8, sequence);
        h[16..32].copy_from_slice(Guid::from_bytes([0xD3; 16]).as_bytes());
        h[32..48].copy_from_slice(Guid::from_bytes([0xD2; 16]).as_bytes());
        h[66..68].copy_from_slice(&1u16.to_le_bytes());
        seal(&mut h, 4);
        img[at..at + 4096].copy_from_slice(&h);
    }

    let mut t = vec![0u8; 65536];
    t[0..4].copy_from_slice(b"regi");
    put32(&mut t, 8, 2);
    for (i, (id, off)) in [(Guid::REGION_BAT, MB), (Guid::REGION_METADATA, 2 * MB)]
        .iter()
        .enumerate()
    {
        let at = 16 + 32 * i;
        t[at..at + 16].copy_from_slice(id.as_bytes());
        put64(&mut t, at + 16, *off as u64);
        put32(&mut t, at + 24, u32::try_from(MB).unwrap());
        put32(&mut t, at + 28, 1);
    }
    seal(&mut t, 4);
    img[196_608..196_608 + 65536].copy_from_slice(&t);
    img[262_144..262_144 + 65536].copy_from_slice(&t);

    let mut params = vec![0u8; 8];
    put32(&mut params, 0, u32::try_from(BLOCK).unwrap());
    let items: [(Guid, Vec<u8>, u32); 5] = [
        (Guid::ITEM_FILE_PARAMETERS, params, 4),
        (
            Guid::ITEM_VIRTUAL_DISK_SIZE,
            (DISK as u64).to_le_bytes().to_vec(),
            6,
        ),
        (Guid::ITEM_VIRTUAL_DISK_ID, vec![0xD1; 16], 6),
        (
            Guid::ITEM_LOGICAL_SECTOR_SIZE,
            u32::try_from(sector).unwrap().to_le_bytes().to_vec(),
            6,
        ),
        (
            Guid::ITEM_PHYSICAL_SECTOR_SIZE,
            4096u32.to_le_bytes().to_vec(),
            6,
        ),
    ];
    let region = &mut img[2 * MB..3 * MB];
    region[0..8].copy_from_slice(b"metadata");
    region[10..12].copy_from_slice(&u16::try_from(items.len()).unwrap().to_le_bytes());
    for (i, (id, bytes, flags)) in items.iter().enumerate() {
        let at = 32 + 32 * i;
        let off = 65536 + 4096 * i;
        region[at..at + 16].copy_from_slice(id.as_bytes());
        put32(region, at + 16, u32::try_from(off).unwrap());
        put32(region, at + 20, u32::try_from(bytes.len()).unwrap());
        put32(region, at + 24, *flags);
        region[off..off + bytes.len()].copy_from_slice(bytes);
    }

    // Fewer blocks than the chunk ratio, so BAT entry i is block i.
    for (block, bytes) in disk.chunks(BLOCK).enumerate().rev() {
        let mb = if lost.contains(&block) {
            1000
        } else if bytes.iter().any(|&b| b != 0) {
            let mb = img.len() / MB;
            img.extend_from_slice(bytes);
            mb as u64
        } else {
            continue;
        };
        put64(&mut img, MB + 8 * block, FULLY_PRESENT | (mb << 20));
    }
    img
}
