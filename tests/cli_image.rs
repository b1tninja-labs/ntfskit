//! The `image` feature's options (`--vhdx`, `--partition`) on small derived VHDX images (see
//! `support::disk`). Derived, not real: the maintainer checks a real VHDX by hand.
#![cfg(feature = "image")]

#[path = "cli_support/mod.rs"]
mod support;

use support::disk::{
    Part, add_backup_gpt, add_backup_gpt_sized, gpt_disk, gpt_disk_sized, set_backup_alternate_lba,
    set_entry_lbas, set_mbr_type, vhdx, vhdx_sized,
};
use support::{HELLO, Opts, Run, TempFile, big, build, run};

#[test]
fn a_file_that_is_not_a_vhdx_is_exit_2() {
    let junk = TempFile::new(&vec![0x41u8; 64 * 1024]);
    let r = run(&["ls", "--vhdx", junk.arg(), "--partition", "1", "\\"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.starts_with("ntfskit: vhdx: "), "{}", r.stderr);
    assert_eq!(r.stdout, b"");
    // `largest` is the default selection and fails the same way.
    assert_eq!(run(&["info", "--vhdx", junk.arg()]).code, 2);
}

#[test]
fn a_missing_vhdx_is_exit_3() {
    let junk = TempFile::new(b"x");
    let missing = format!("{}.missing", junk.arg());
    let r = run(&["ls", "--vhdx", &missing, "\\"]);
    assert_eq!(r.code, 3, "{}", r.stderr);
}

#[test]
fn vhdx_and_partition_usage_errors() {
    let junk = TempFile::new(b"x");
    for args in [
        vec!["ls", "--vhdx", junk.arg(), "--partition", "0", "\\"],
        vec!["ls", "--vhdx", junk.arg(), "--partition", "two", "\\"],
        vec!["ls", "--vhdx", junk.arg(), "--offset", "1", "\\"],
        vec!["info", "--vhdx", junk.arg(), "--length", "1"],
        // An image path and --vhdx together is one positional too many.
        vec!["ls", junk.arg(), "--vhdx", junk.arg(), "\\"],
        vec!["ls", "--vhdx", "--partition", "1", "\\"],
    ] {
        let r = run(&args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.stderr);
    }
}

/// Where the large NTFS partition starts: 1.75 MiB, so its volume (320 KiB) crosses a VHDX block
/// boundary and `big.bin` lies in the second block.
const LARGE_LBA: u64 = 3584;
/// Where the small NTFS partition starts: 3 MiB.
const SMALL_LBA: u64 = 6144;

/// Three used GPT entries: 1 is not NTFS; 2 is the NTFS volume, clean, in the largest partition;
/// 3 is the same volume with the dirty flag set, in a smaller partition. Slot 1 is unused, so the
/// Nth used entry is not the Nth slot.
fn disk(lost: &[usize]) -> TempFile {
    TempFile::new(&vhdx(&gpt_bytes(), lost))
}

/// The same disk with one byte inverted after its CRCs were computed.
fn disk_with_flip(at: usize) -> TempFile {
    let mut bytes = gpt_bytes();
    bytes[at] ^= 0xFF;
    TempFile::new(&vhdx(&bytes, &[]))
}

fn gpt_bytes() -> Vec<u8> {
    let dirty = build(Opts {
        dirty: true,
        ..Opts::default()
    });
    let parts = [
        Part {
            slot: 0,
            first_lba: 64,
            sectors: 128,
            content: vec![0x41; 128 * 512],
        },
        Part {
            slot: 2,
            first_lba: LARGE_LBA,
            sectors: 2048,
            content: build(Opts::default()),
        },
        Part {
            slot: 3,
            first_lba: SMALL_LBA,
            sectors: 640,
            content: dirty,
        },
    ];
    gpt_disk(&parts)
}

/// `info` succeeded and read the volume at `lba` with that dirty flag.
fn assert_volume(r: &Run, lba: u64, dirty: &str) {
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    for expected in [
        format!("volume offset in image: {}\n", lba * 512),
        format!("(dirty: {dirty},"),
    ] {
        assert!(out.contains(&expected), "missing {expected:?} in:\n{out}");
    }
}

#[test]
fn partition_n_selects_the_nth_used_entry() {
    let img = disk(&[]);
    let info = |n: &str| run(&["info", "--vhdx", img.arg(), "--partition", n]);
    assert_volume(&info("2"), LARGE_LBA, "no");
    assert_volume(&info("3"), SMALL_LBA, "yes");
}

#[test]
fn largest_is_the_default_and_picks_the_largest_entry() {
    let img = disk(&[]);
    assert_volume(&run(&["info", "--vhdx", img.arg()]), LARGE_LBA, "no");
    let named = run(&["info", "--vhdx", img.arg(), "--partition", "largest"]);
    assert_volume(&named, LARGE_LBA, "no");
}

#[test]
fn ls_and_cat_read_through_the_vhdx_and_the_gpt() {
    let img = disk(&[]);
    let ls = run(&["ls", "--vhdx", img.arg(), "\\"]);
    assert_eq!(ls.code, 0, "{}", ls.stderr);
    let out = ls.out();
    for name in ["big.bin", "docs", "hello.txt"] {
        assert!(out.contains(name), "missing {name:?} in:\n{out}");
    }
    for (path, content) in [("\\hello.txt", HELLO.to_vec()), ("\\big.bin", big())] {
        let cat = run(&["cat", "--vhdx", img.arg(), "--partition", "2", path]);
        assert_eq!(cat.code, 0, "{}", cat.stderr);
        assert_eq!(cat.stdout, content, "{path}");
    }
}

#[test]
fn a_partition_number_past_the_last_is_exit_2() {
    let img = disk(&[]);
    let r = run(&["ls", "--vhdx", img.arg(), "--partition", "4", "\\"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(
        r.stderr,
        "ntfskit: no such partition (3 used GPT entries on the disk)\n"
    );
    assert_eq!(r.stdout, b"");
}

#[test]
fn a_partition_that_is_not_ntfs_is_exit_2() {
    let img = disk(&[]);
    let r = run(&["ls", "--vhdx", img.arg(), "--partition", "1", "\\"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.starts_with("ntfskit: invalid "), "{}", r.stderr);
    assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
    assert_eq!(r.stdout, b"");
}

/// A block table that points past the end of the file is a bad image, not an I/O error.
#[test]
fn a_bad_block_under_the_volume_is_exit_2() {
    // Block 1 holds the start of partition 2; the GPT is in block 0 and reads.
    let img = disk(&[1]);
    let r = run(&["ls", "--vhdx", img.arg(), "--partition", "2", "\\"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
    assert_eq!(r.stdout, b"");
}

/// A primary GPT whose header or entry array does not match its CRC is refused when there is no
/// backup GPT.
#[test]
fn a_gpt_with_a_bad_crc_is_exit_2() {
    // Flip a byte of the disk GUID (header, LBA 1) and of the first entry's name (entry array, LBA 2) in turn.
    for at in [512 + 56, 1024 + 56] {
        let img = disk_with_flip(at);
        let r = run(&["ls", "--vhdx", img.arg(), "\\"]);
        assert_eq!(r.code, 2, "{}", r.stderr);
        assert!(r.stderr.starts_with("ntfskit: gpt "), "{}", r.stderr);
        assert_eq!(r.stdout, b"");
    }
}

/// The last block of the 4 MiB disk, and where the backup entry array usually sits: the 32 blocks
/// before it.
const LAST_LBA: u64 = 8191;
const BACKUP_ARRAY_LBA: u64 = LAST_LBA - 32;

/// The disk with a backup GPT, then the bytes at `flips` inverted.
fn backup_disk(array_lba: u64, flips: &[usize]) -> TempFile {
    let mut bytes = gpt_bytes();
    add_backup_gpt(&mut bytes, array_lba);
    for &at in flips {
        bytes[at] ^= 0xFF;
    }
    TempFile::new(&vhdx(&bytes, &[]))
}

/// A byte of the disk GUID in the header at `lba`.
fn header_byte(lba: u64) -> usize {
    usize::try_from(lba * 512).unwrap() + 56
}

/// A byte of the first entry's name in the array at `lba`.
fn array_byte(lba: u64) -> usize {
    usize::try_from(lba * 512).unwrap() + 56
}

/// `info` read partition 2 and stderr is the one warning, naming what was wrong with the primary.
fn assert_from_backup(r: &Run, fault: &str) {
    assert_volume(r, LARGE_LBA, "no");
    assert_eq!(
        r.stderr,
        format!("ntfskit: warning: primary GPT {fault}; using the backup GPT\n")
    );
}

#[test]
fn a_damaged_primary_gpt_falls_back_to_the_backup() {
    for (at, fault) in [
        (header_byte(1), "header: GPT header CRC does not match"),
        (array_byte(2), "entries: GPT entry array CRC does not match"),
        // The signature: the header does not parse at all.
        (512, "header: GPT header signature is not \"EFI PART\""),
    ] {
        let img = backup_disk(BACKUP_ARRAY_LBA, &[at]);
        assert_from_backup(&run(&["info", "--vhdx", img.arg()]), fault);
    }
}

/// The backup array is where the backup header says, not at a fixed distance from the end.
#[test]
fn the_backup_entry_array_is_read_from_its_own_lba() {
    let img = backup_disk(8100, &[header_byte(1)]);
    let r = run(&["info", "--vhdx", img.arg()]);
    assert_from_backup(&r, "header: GPT header CRC does not match");
}

/// LBA 0 shares the lost block with the primary GPT: nothing says the disk is still a GPT disk.
#[test]
fn an_unreadable_lba_0_rules_out_the_backup() {
    let mut bytes = gpt_bytes();
    add_backup_gpt(&mut bytes, BACKUP_ARRAY_LBA);
    // VHDX block 0 holds the primary GPT; partition 2 is in block 1.
    let img = TempFile::new(&vhdx(&bytes, &[0]));
    let r = run(&["info", "--vhdx", img.arg()]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr.starts_with("ntfskit: gpt primary header: vhdx: ")
            && r.stderr.contains("; backup not used: LBA 0: vhdx: "),
        "{}",
        r.stderr
    );
    assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
}

/// A disk reformatted with a legacy MBR can keep a stale backup GPT: it must not be used.
#[test]
fn a_backup_gpt_is_not_used_without_a_protective_mbr() {
    for (at, value, fault) in [
        (None, 0x07, "LBA 0 holds no protective MBR"),
        // No 0xAA55 signature: no MBR at all.
        (Some(510), 0xEE, "LBA 0: MBR signature"),
    ] {
        let mut bytes = gpt_bytes();
        add_backup_gpt(&mut bytes, BACKUP_ARRAY_LBA);
        set_mbr_type(&mut bytes, value);
        if let Some(at) = at {
            bytes[at] = 0;
        }
        bytes[header_byte(1)] ^= 0xFF;
        let img = TempFile::new(&vhdx(&bytes, &[]));
        let r = run(&["ls", "--vhdx", img.arg(), "\\"]);
        assert_eq!(r.code, 2, "{}{}", r.stderr, r.out());
        assert!(
            r.stderr.contains(&format!("; backup not used: {fault}")),
            "{}",
            r.stderr
        );
        assert_eq!(r.stdout, b"");
    }
}

/// Used entry 1 ends past the disk (or before it starts): the others are still readable.
#[test]
fn a_bad_gpt_entry_blocks_only_itself() {
    for (first, last) in [(64, 1 << 40), (200, 100)] {
        let mut bytes = gpt_bytes();
        set_entry_lbas(&mut bytes, 0, first, last);
        let img = TempFile::new(&vhdx(&bytes, &[]));
        for partition in ["2", "largest"] {
            let r = run(&["info", "--vhdx", img.arg(), "--partition", partition]);
            assert_volume(&r, LARGE_LBA, "no");
            assert!(
                r.stderr.starts_with("ntfskit: warning: gpt entry 1: ")
                    && r.stderr.ends_with("; skipped\n"),
                "{}",
                r.stderr
            );
        }
        let r = run(&["info", "--vhdx", img.arg(), "--partition", "1"]);
        assert_eq!(r.code, 2, "{}", r.stderr);
        assert!(
            r.stderr.starts_with("ntfskit: gpt entry 1: "),
            "{}",
            r.stderr
        );
        assert_eq!(r.stdout, b"");
    }
}

#[test]
fn a_good_primary_gpt_is_used_without_a_warning() {
    for flips in [&[][..], &[header_byte(LAST_LBA)]] {
        let img = backup_disk(BACKUP_ARRAY_LBA, flips);
        let r = run(&["info", "--vhdx", img.arg()]);
        assert_volume(&r, LARGE_LBA, "no");
        assert_eq!(r.stderr, "", "{flips:?}");
    }
}

#[test]
fn both_gpt_copies_damaged_is_one_line_and_exit_2() {
    for (at, fault) in [
        (
            header_byte(LAST_LBA),
            "header: GPT header CRC does not match",
        ),
        (
            array_byte(BACKUP_ARRAY_LBA),
            "entries: GPT entry array CRC does not match",
        ),
    ] {
        let img = backup_disk(BACKUP_ARRAY_LBA, &[header_byte(1), at]);
        let r = run(&["ls", "--vhdx", img.arg(), "\\"]);
        assert_eq!(r.code, 2, "{}", r.stderr);
        assert_eq!(
            r.stderr,
            format!("ntfskit: gpt primary header: GPT header CRC does not match; backup {fault}\n")
        );
        assert_eq!(r.stdout, b"");
    }
}

/// CRCs alone do not make a backup: its `AlternateLBA` must name the primary header.
#[test]
fn a_backup_that_does_not_point_at_the_primary_is_refused() {
    let mut bytes = gpt_bytes();
    add_backup_gpt(&mut bytes, BACKUP_ARRAY_LBA);
    set_backup_alternate_lba(&mut bytes, 2);
    bytes[header_byte(1)] ^= 0xFF;
    let img = TempFile::new(&vhdx(&bytes, &[]));
    let r = run(&["ls", "--vhdx", img.arg(), "\\"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("backup header: AlternateLBA is 2 but the other header is at LBA 1"),
        "{}",
        r.stderr
    );
    assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
}

/// A 4Kn disk: every LBA counts 4,096-byte blocks. The NTFS volumes inside keep their 512-byte
/// sectors: nothing here is about NTFS on 4,096-byte sectors.
const K: usize = 4096;
/// The partitions of [`gpt_bytes`] at the same byte offsets, in 4,096-byte blocks.
const LARGE_LBA_4K: u64 = LARGE_LBA / 8;
const SMALL_LBA_4K: u64 = SMALL_LBA / 8;
/// The last block of the 4 MiB disk, and where the backup entry array usually sits: the 4 blocks
/// before it.
const LAST_LBA_4K: u64 = 1023;
const BACKUP_ARRAY_LBA_4K: u64 = LAST_LBA_4K - 4;

fn gpt_bytes_4k() -> Vec<u8> {
    let dirty = build(Opts {
        dirty: true,
        ..Opts::default()
    });
    let parts = [
        Part {
            slot: 0,
            first_lba: 8,
            sectors: 16,
            content: vec![0x41; 16 * K],
        },
        Part {
            slot: 2,
            first_lba: LARGE_LBA_4K,
            sectors: 256,
            content: build(Opts::default()),
        },
        Part {
            slot: 3,
            first_lba: SMALL_LBA_4K,
            sectors: 80,
            content: dirty,
        },
    ];
    gpt_disk_sized(&parts, K)
}

fn image_4k(bytes: &[u8]) -> TempFile {
    TempFile::new(&vhdx_sized(bytes, &[], K))
}

/// The 4Kn disk with a backup GPT.
fn backup_bytes_4k(array_lba: u64) -> Vec<u8> {
    let mut bytes = gpt_bytes_4k();
    add_backup_gpt_sized(&mut bytes, array_lba, K);
    bytes
}

/// The byte offset of `lba` on the 4Kn disk.
fn at_4k(lba: u64) -> usize {
    usize::try_from(lba).unwrap() * K
}

/// `info` read the volume at 4,096-byte block `lba` with that dirty flag.
fn assert_volume_4k(r: &Run, lba: u64, dirty: &str) {
    // `assert_volume` counts in 512-byte units.
    assert_volume(r, lba * 8, dirty);
}

#[test]
fn a_4kn_gpt_is_read_with_the_vhdx_sector_size() {
    let img = image_4k(&gpt_bytes_4k());
    for (partition, lba, dirty) in [
        ("2", LARGE_LBA_4K, "no"),
        ("3", SMALL_LBA_4K, "yes"),
        ("largest", LARGE_LBA_4K, "no"),
    ] {
        let r = run(&["info", "--vhdx", img.arg(), "--partition", partition]);
        assert_volume_4k(&r, lba, dirty);
        assert_eq!(r.stderr, "", "{partition}");
    }
    let cat = run(&["cat", "--vhdx", img.arg(), "\\big.bin"]);
    assert_eq!(cat.code, 0, "{}", cat.stderr);
    assert_eq!(cat.stdout, big());
}

#[test]
fn a_damaged_4kn_primary_gpt_falls_back_to_the_backup() {
    // The second backup array is not where it usually sits: it is read from its own LBA.
    for (array_lba, at, fault) in [
        (
            BACKUP_ARRAY_LBA_4K,
            at_4k(1) + 56,
            "header: GPT header CRC does not match",
        ),
        (
            BACKUP_ARRAY_LBA_4K,
            at_4k(2) + 56,
            "entries: GPT entry array CRC does not match",
        ),
        (
            1000,
            at_4k(1),
            "header: GPT header signature is not \"EFI PART\"",
        ),
        // Past the first 512 bytes of the header's block: the whole block is read and checked.
        (
            BACKUP_ARRAY_LBA_4K,
            at_4k(1) + 1000,
            "header: a reserved GPT header field is not zero",
        ),
    ] {
        let mut bytes = backup_bytes_4k(array_lba);
        bytes[at] ^= 0xFF;
        let img = image_4k(&bytes);
        let r = run(&["info", "--vhdx", img.arg()]);
        assert_volume_4k(&r, LARGE_LBA_4K, "no");
        assert_eq!(
            r.stderr,
            format!("ntfskit: warning: primary GPT {fault}; using the backup GPT\n")
        );
    }
}

#[test]
fn a_4kn_backup_gpt_needs_a_protective_mbr() {
    let mut bytes = backup_bytes_4k(BACKUP_ARRAY_LBA_4K);
    set_mbr_type(&mut bytes, 0x07);
    bytes[at_4k(1) + 56] ^= 0xFF;
    let img = image_4k(&bytes);
    let r = run(&["ls", "--vhdx", img.arg(), "\\"]);
    assert_eq!(r.code, 2, "{}{}", r.stderr, r.out());
    assert!(
        r.stderr
            .contains("; backup not used: LBA 0 holds no protective MBR"),
        "{}",
        r.stderr
    );
    assert_eq!(r.stdout, b"");
}

/// The MBR's LBAs count 4,096-byte blocks: a record of 1,024 blocks from LBA 1 ends one block past
/// this disk, though it would fit if the disk were counted in 512-byte blocks.
#[test]
fn a_4kn_mbr_record_is_checked_in_4096_byte_blocks() {
    let mut bytes = backup_bytes_4k(BACKUP_ARRAY_LBA_4K);
    // SizeInLBA of the first record: offset 446 + 12 (`diskkit/docs/sources.md`, Table 5.2).
    bytes[458..462].copy_from_slice(&1024u32.to_le_bytes());
    bytes[at_4k(1) + 56] ^= 0xFF;
    let img = image_4k(&bytes);
    let r = run(&["ls", "--vhdx", img.arg(), "\\"]);
    assert_eq!(r.code, 2, "{}{}", r.stderr, r.out());
    assert!(
        r.stderr
            .contains("; backup not used: LBA 0: MBR partition record 0 extends past the end"),
        "{}",
        r.stderr
    );
}

/// The VHDX's sector size is the only one tried: a GPT laid out for the other size is not found.
#[test]
fn a_gpt_for_another_sector_size_than_the_vhdx_states_is_not_found() {
    for (bytes, sector) in [(gpt_bytes(), K), (gpt_bytes_4k(), 512)] {
        let img = TempFile::new(&vhdx_sized(&bytes, &[], sector));
        let r = run(&["ls", "--vhdx", img.arg(), "\\"]);
        assert_eq!(r.code, 2, "{sector}: {}{}", r.stderr, r.out());
        assert!(
            r.stderr.starts_with("ntfskit: gpt primary header: "),
            "{sector}: {}",
            r.stderr
        );
        assert_eq!(r.stdout, b"");
    }
}
