//! The `image` feature's options (`--vhdx`, `--partition`). Only the failure paths are tested:
//! no derived VHDX exists here, and the maintainer checks a real one by hand.
#![cfg(feature = "image")]

mod support;

use support::{TempFile, run};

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
