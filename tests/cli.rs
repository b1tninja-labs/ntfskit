//! Runs the built `ntfskit` binary on small derived images (see `support`) and checks the output
//! and the exit codes. Derived, not real: a pass shows the CLI follows the library, not that
//! Windows agrees with the layouts.

#[path = "cli_support/mod.rs"]
mod support;

use support::{ADS, HELLO, NOTE, Opts, TempFile, big, build, run};

fn image() -> TempFile {
    TempFile::new(&build(Opts::default()))
}

#[test]
fn info_prints_geometry_version_and_mirror() {
    let img = image();
    let r = run(&["info", img.arg()]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    for expected in [
        "volume offset in image: 0",
        "volume size: 327680 bytes",
        "bytes per sector: 512",
        "sectors per cluster: 2",
        "cluster size: 1024 bytes",
        "total sectors: 640",
        "serial: 0xabcdef0123456789",
        "mft: cluster 8 (byte 8192), record size 1024 bytes",
        "mft size: 131072 bytes (128 records)",
        "mft mirror: cluster 4 (byte 4096)",
        "index record size: 4096 bytes",
        "ntfs version: 3.1",
        "(dirty: no,",
        "mirror: 4 records compared, 4 same, 0 differ, 0 unreadable",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in:\n{out}");
    }
}

#[test]
fn info_reports_the_dirty_flag() {
    let img = TempFile::new(&build(Opts {
        dirty: true,
        ..Opts::default()
    }));
    let r = run(&["info", img.arg()]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.out().contains("volume flags: 0x0001 (dirty: yes,"));
}

#[test]
fn info_reports_a_differing_mirror() {
    let img = TempFile::new(&build(Opts {
        mirror_differs: true,
        ..Opts::default()
    }));
    let r = run(&["info", img.arg()]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.out()
            .contains("mirror: 4 records compared, 3 same, 1 differ, 0 unreadable"),
        "{}",
        r.out()
    );
}

#[test]
fn ls_lists_the_root_once_per_file() {
    let img = image();
    let r = run(&["ls", img.arg(), "\\"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    // The DOS twin HELLO~1.TXT is the same file as hello.txt and is not listed.
    assert_eq!(
        r.out(),
        "       7 f         2048 big.bin\n       8 d            0 docs\n       6 f           10 hello.txt\n"
    );
}

#[test]
fn ls_accepts_both_separators_in_a_subdirectory() {
    let img = image();
    for path in ["\\docs", "/docs", "docs\\", "/docs/"] {
        let r = run(&["ls", img.arg(), path]);
        assert_eq!(r.code, 0, "{path}: {}", r.stderr);
        assert_eq!(r.out(), "       9 f            4 note.txt\n", "{path}");
    }
}

#[test]
fn ls_folds_case_with_the_volume_table() {
    let img = TempFile::new(&build(Opts {
        upcase: true,
        ..Opts::default()
    }));
    let r = run(&["ls", img.arg(), "\\DoCs"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.out().contains("note.txt"));
    assert_eq!(r.stderr, "", "a loaded $UpCase needs no warning");
}

#[test]
fn ls_falls_back_to_ascii_folding_and_says_so() {
    let img = image(); // no $UpCase record
    let r = run(&["ls", img.arg(), "\\DOCS"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.out().contains("note.txt"));
    assert!(
        r.stderr.contains("$UpCase not loaded") && r.stderr.contains("ASCII"),
        "{}",
        r.stderr
    );
}

#[test]
fn ls_of_a_file_is_a_path_error() {
    let img = image();
    let r = run(&["ls", img.arg(), "\\hello.txt"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.stdout, b"");
}

#[test]
fn cat_writes_a_resident_stream() {
    let img = image();
    let r = run(&["cat", img.arg(), "\\hello.txt"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, HELLO);
    let r = run(&["cat", img.arg(), "docs/note.txt"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, NOTE);
}

#[test]
fn cat_writes_a_non_resident_stream() {
    let img = image();
    let r = run(&["cat", img.arg(), "\\big.bin"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, big());
}

#[test]
fn cat_reads_a_named_stream() {
    let img = image();
    let r = run(&["cat", img.arg(), "\\hello.txt", "--stream", "ads"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, ADS);
    let r = run(&["cat", img.arg(), "\\hello.txt", "--stream=ads"]);
    assert_eq!(r.stdout, ADS);
    let r = run(&["cat", img.arg(), "\\hello.txt", "--stream", "nope"]);
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains("no data stream named nope"),
        "{}",
        r.stderr
    );
    assert_eq!(r.stdout, b"");
}

#[test]
fn cat_refuses_beyond_the_cap_and_writes_nothing() {
    let img = image();
    let r = run(&["cat", img.arg(), "\\hello.txt", "--max", "9"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.stdout, b"", "nothing is written before the refusal");
    assert!(
        r.stderr.contains("10 bytes, over the cap of 9") && r.stderr.contains("--max"),
        "{}",
        r.stderr
    );
    // The cap is inclusive: a stream of exactly --max bytes is written.
    let r = run(&["cat", img.arg(), "\\hello.txt", "--max", "10"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, HELLO);
}

#[test]
fn cat_of_a_directory_has_no_data_stream() {
    let img = image();
    let r = run(&["cat", img.arg(), "\\docs"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.stdout, b"");
}

#[test]
fn a_missing_path_is_exit_2() {
    let img = TempFile::new(&build(Opts {
        upcase: true,
        ..Opts::default()
    }));
    for args in [
        ["cat", img.arg(), "\\nope.txt"],
        ["ls", img.arg(), "\\docs\\nope"],
        ["cat", img.arg(), "\\..\\hello.txt"],
    ] {
        let r = run(&args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        assert_eq!(r.stdout, b"");
        assert_eq!(r.stderr.lines().count(), 1, "one line: {}", r.stderr);
    }
}

#[test]
fn a_file_that_is_not_ntfs_is_exit_2() {
    let img = TempFile::new(&vec![0x41u8; 64 * 1024]);
    for command in ["info", "ls", "cat"] {
        let args: Vec<&str> = match command {
            "info" => vec![command, img.arg()],
            _ => vec![command, img.arg(), "\\"],
        };
        let r = run(&args);
        assert_eq!(r.code, 2, "{command}: {}", r.stderr);
        assert_eq!(r.stdout, b"");
    }
    let tiny = TempFile::new(b"short");
    assert_eq!(run(&["info", tiny.arg()]).code, 2);
}

#[test]
fn a_missing_image_file_is_exit_3() {
    let img = image();
    let missing = format!("{}.missing", img.arg());
    let r = run(&["info", &missing]);
    assert_eq!(r.code, 3);
    assert!(r.stderr.contains("cannot open"), "{}", r.stderr);
    // A directory is not an image either.
    let dir = std::env::temp_dir();
    assert_eq!(run(&["info", dir.to_str().unwrap()]).code, 3);
}

#[test]
fn bad_usage_is_exit_1() {
    let img = image();
    let cases: Vec<Vec<&str>> = vec![
        vec![],
        vec!["frobnicate"],
        vec!["info"],
        vec!["info", img.arg(), "extra"],
        vec!["ls", img.arg()],
        vec!["cat", img.arg()],
        vec!["info", img.arg(), "--bogus", "1"],
        vec!["ls", img.arg(), "\\", "--max", "1"],
        vec!["ls", img.arg(), "\\", "--length", "1"],
        vec!["info", img.arg(), "--stream", "x"],
        vec!["info", img.arg(), "--offset"],
        vec!["info", img.arg(), "--offset", "-1"],
        vec!["info", img.arg(), "--offset", "abc"],
        vec!["info", img.arg(), "--offset", "0", "--offset", "0"],
        vec!["cat", img.arg(), "\\hello.txt", "--max", "lots"],
    ];
    for args in cases {
        let r = run(&args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.stderr);
        assert_eq!(r.stdout, b"", "{args:?}");
        assert!(r.stderr.starts_with("ntfskit: "), "{args:?}: {}", r.stderr);
    }
}

#[test]
fn offset_selects_the_volume_inside_a_larger_image() {
    // A whole-disk-like file: 4,096 bytes of something else, then the volume.
    let mut disk = vec![0x5Au8; 4096];
    disk.extend_from_slice(&build(Opts::default()));
    let img = TempFile::new(&disk);

    let r = run(&["cat", img.arg(), "\\hello.txt", "--offset", "4096"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, HELLO);
    let r = run(&["cat", img.arg(), "\\big.bin", "--offset=4096"]);
    assert_eq!(r.stdout, big(), "non-resident reads add the offset too");
    let r = run(&["ls", img.arg(), "\\docs", "--offset", "4096"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.out().contains("note.txt"));
    let r = run(&["info", img.arg(), "--offset", "4096"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.out().contains("volume offset in image: 4096"));
    assert!(r.out().contains("mirror: 4 records compared, 4 same"));

    // Without the offset the first sector is not a boot sector.
    assert_eq!(run(&["info", img.arg()]).code, 2);
    // An offset past the end of the file is a usage error.
    let past = (disk.len() + 1).to_string();
    assert_eq!(run(&["info", img.arg(), "--offset", &past]).code, 1);
}

#[test]
fn length_limits_the_volume() {
    let mut disk = build(Opts::default());
    let volume = disk.len();
    disk.extend_from_slice(&[0u8; 8192]); // trailing space after the volume
    let img = TempFile::new(&disk);
    let exact = volume.to_string();
    let r = run(&["info", img.arg(), "--length", &exact]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    // A window shorter than the volume the boot sector declares is a bad volume.
    let short = (volume - 1024).to_string();
    assert_eq!(run(&["info", img.arg(), "--length", &short]).code, 2);
    // A window longer than the file is a usage error.
    let long = (disk.len() + 1).to_string();
    assert_eq!(run(&["info", img.arg(), "--length", &long]).code, 1);
}

#[test]
fn the_image_is_never_modified() {
    let bytes = build(Opts::default());
    let img = TempFile::new(&bytes);
    for args in [
        vec!["info", img.arg()],
        vec!["ls", img.arg(), "\\"],
        vec!["cat", img.arg(), "\\big.bin"],
    ] {
        assert_eq!(run(&args).code, 0);
    }
    assert_eq!(std::fs::read(img.path()).unwrap(), bytes);
}

#[test]
fn help_and_version() {
    for flag in ["--help", "-h"] {
        let r = run(&[flag]);
        assert_eq!(r.code, 0);
        let out = r.out();
        assert!(out.contains("USAGE:") && out.contains("--offset"), "{out}");
        assert!(
            out.contains("partition"),
            "the help says no partition tables"
        );
        let (_, examples) = out
            .split_once("\nEXAMPLES:\n")
            .expect("an EXAMPLES section");
        for command in ["info", "ls", "stat", "cat", "extract"] {
            assert!(
                examples.contains(&format!("    ntfskit {command} ")),
                "no example of {command}: {examples}"
            );
        }
    }
    let r = run(&["--version"]);
    assert_eq!(r.code, 0);
    assert_eq!(r.out(), format!("ntfskit {}\n", env!("CARGO_PKG_VERSION")));
    // Help after a command is still help.
    assert_eq!(run(&["ls", "--help"]).code, 0);
}
