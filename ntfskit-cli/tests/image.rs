//! The `image` feature's options (`--vhdx`, `--partition`) on small derived VHDX images (see
//! `support::disk`). Derived, not real: the maintainer checks a real VHDX by hand.
#![cfg(feature = "image")]

mod support;

use support::disk::{Part, gpt_disk, vhdx};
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

/// A primary GPT whose header or entry array does not match its CRC is refused, not read (no backup fallback).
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
