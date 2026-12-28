//! `stat`, `--json`, `extract` and the hostile-input behaviour, on derived images (see `support`).
//! Derived, not real: a pass shows the CLI follows the library and the documents, not Windows.

#[path = "cli_support/mod.rs"]
mod support;

use support::{HELLO, NOTE, Opts, TIMES, TempDir, TempFile, big, build, run};

// `$UpCase` is present everywhere here, so stderr holds only what a test provokes.
fn image() -> TempFile {
    with(Opts::default())
}

fn with(opts: Opts) -> TempFile {
    TempFile::new(&build(Opts {
        upcase: true,
        ..opts
    }))
}

fn no_temp_left(dir: &TempDir) {
    for entry in dir.listing() {
        assert!(!entry.contains(".ntfskit-tmp"), "left behind: {entry}");
    }
}

// ---- stat -------------------------------------------------------------------------------------

#[test]
fn stat_describes_a_resident_file() {
    let img = image();
    let r = run(&["stat", img.arg(), "\\hello.txt"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    for expected in [
        "record: 6\n",
        "sequence: 1\n",
        "type: file\n",
        "in use: yes\n",
        "hard link count: 1\n",
        "size: 10\n",
        "allocated: resident\n",
        "flags: name flags 0x00000000, reparse: no, compressed: no, sparse: no, encrypted: no\n",
        "created: 1970-01-01T00:00:00.0000000Z (raw 116444736000000000)\n",
        "modified: 9999-12-31T23:59:59.9999999Z (raw 2650467743999999999)\n",
        "mft changed: out of range (raw 18446744073709551615)\n",
        "accessed: 1601-01-01T00:00:00.0000000Z (raw 0)\n",
        "names: 1\n  parent 5 win32 hello.txt\n",
        "data streams: 2\n",
        "  (unnamed): 10 bytes, resident\n",
        "  ads: 3 bytes, resident\n",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in:\n{out}");
    }
    assert_eq!(TIMES[3], 0, "the fixture says accessed is zero");
}

#[test]
fn stat_json_has_stable_keys_and_both_time_forms() {
    let img = image();
    let r = run(&["stat", img.arg(), "/hello.txt", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let expected = concat!(
        r#"{"path":"/hello.txt","record":6,"sequence":1,"type":"file","in_use":true,"#,
        r#""hard_link_count":1,"size":10,"allocated":null,"#,
        r#""flags":{"name_flags":0,"reparse":false,"compressed":false,"sparse":false,"encrypted":false},"#,
        r#""times":{"created":{"raw":116444736000000000,"iso":"1970-01-01T00:00:00.0000000Z"},"#,
        r#""modified":{"raw":2650467743999999999,"iso":"9999-12-31T23:59:59.9999999Z"},"#,
        r#""mft_changed":{"raw":18446744073709551615,"iso":null},"#,
        r#""accessed":{"raw":0,"iso":"1601-01-01T00:00:00.0000000Z"}},"#,
        r#""names":[{"parent":5,"namespace":"win32","name":"hello.txt"}],"#,
        r#""streams":[{"name":"","resident":true,"size":10,"allocated":null,"compressed":false,"sparse":false,"encrypted":false},"#,
        r#"{"name":"ads","resident":true,"size":3,"allocated":null,"compressed":false,"sparse":false,"encrypted":false}]}"#,
        "\n"
    );
    assert_eq!(r.out(), expected);
}

#[test]
fn stat_describes_a_directory_and_a_non_resident_file() {
    let img = image();
    let r = run(&["stat", img.arg(), "\\docs"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    assert!(out.contains("type: directory\n"), "{out}");
    assert!(out.contains("size: none\n"), "{out}");
    assert!(out.contains("times: none"), "{out}");
    assert!(out.contains("data streams: 0\n"), "{out}");
    let r = run(&["stat", img.arg(), "\\big.bin"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    assert!(out.contains("size: 2048\nallocated: 2048\n"), "{out}");
    assert!(
        out.contains("  (unnamed): 2048 bytes, non-resident, allocated 2048\n"),
        "{out}"
    );
}

#[test]
fn stat_of_a_missing_path_or_a_reparse_point_is_exit_2() {
    let img = with(Opts {
        extras: true,
        ..Opts::default()
    });
    assert_eq!(run(&["stat", img.arg(), "\\nope"]).code, 2);
    let r = run(&["stat", img.arg(), "\\x\\link2"]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("reparse point"), "{}", r.stderr);
    assert_eq!(run(&["stat", img.arg(), "\\x\\link1"]).code, 2);
}

// ---- json -------------------------------------------------------------------------------------

#[test]
fn info_json() {
    let img = image();
    let r = run(&["info", img.arg(), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    assert!(
        out.starts_with(r#"{"volume_offset":0,"volume_size":327680,"bytes_per_sector":512,"#),
        "{out}"
    );
    for expected in [
        r#""serial":"0xabcdef0123456789""#,
        r#""mft":{"lcn":8,"offset":8192,"record_size":1024,"size":131072,"records":128}"#,
        r#""ntfs_version":"3.1""#,
        r#""volume_flags":{"bits":0,"dirty":false,"chkdsk_underway":false,"modified_by_chkdsk":false}"#,
        r#""volume_info_error":null"#,
        r#""mirror":{"compared":4,"same":4,"differ":0,"unreadable":0}}"#,
    ] {
        assert!(out.contains(expected), "missing {expected} in:\n{out}");
    }
    assert!(out.ends_with("}\n"));
    assert_eq!(out.matches('\n').count(), 1, "one document, one line");
}

#[test]
fn ls_json() {
    let img = image();
    let r = run(&["ls", img.arg(), "\\", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.out(),
        concat!(
            r#"{"path":"\\","entries":["#,
            r#"{"record":7,"type":"file","size":2048,"name":"big.bin"},"#,
            r#"{"record":8,"type":"dir","size":0,"name":"docs"},"#,
            r#"{"record":6,"type":"file","size":10,"name":"hello.txt"}]}"#,
            "\n"
        )
    );
}

#[test]
fn json_escapes_hostile_names() {
    let img = with(Opts {
        hostile: true,
        ..Opts::default()
    });
    let r = run(&["ls", img.arg(), "\\h1", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    // NUL as \u0000; the unpaired surrogate D800 as U+FFFD; the others verbatim.
    assert!(out.contains(r#""name":"a\u0000b""#), "{out}");
    assert!(out.contains("\"name\":\"a\u{fffd}b\""), "{out}");
    assert!(out.contains(r#""name":"a/b""#), "{out}");
    let r = run(&["ls", img.arg(), "\\h2", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    assert!(
        out.contains(r#""name":"evil\\..\\..\\escape.txt""#),
        "{out}"
    );
    assert!(out.contains(r#""name":"..""#), "{out}");
    // The text form survives them too.
    assert_eq!(run(&["ls", img.arg(), "\\h1"]).code, 0);
    assert_eq!(run(&["ls", img.arg(), "\\h2"]).code, 0);
}

#[test]
fn json_is_refused_where_it_does_not_apply() {
    let img = image();
    assert_eq!(run(&["cat", img.arg(), "\\hello.txt", "--json"]).code, 1);
}

// ---- extract ----------------------------------------------------------------------------------

#[test]
fn extract_a_file() {
    let img = image();
    let out = TempDir::new();
    let target = out.join("o");
    let r = run(&["extract", img.arg(), "\\hello.txt", &target]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.out()
            .starts_with("extracted 1 files and 0 directories (10 bytes) to "),
        "{}",
        r.out()
    );
    assert_eq!(
        std::fs::read(out.path().join("o/hello.txt")).unwrap(),
        HELLO
    );
    assert_eq!(out.listing(), ["o/", "o/hello.txt"]);
}

#[test]
fn extract_a_tree_and_the_root() {
    let img = image();
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "/docs", &out.join("a")]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(out.listing(), ["a/", "a/docs/", "a/docs/note.txt"]);
    assert_eq!(
        std::fs::read(out.path().join("a/docs/note.txt")).unwrap(),
        NOTE
    );

    let r = run(&["extract", img.arg(), "\\", &out.join("b"), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.out().replace(&out.join("b").replace('\\', "\\\\"), "OUT"),
        "{\"outdir\":\"OUT\",\"files\":3,\"directories\":1,\"bytes\":2062,\"skipped\":[],\"skipped_omitted\":0}\n"
    );
    assert_eq!(std::fs::read(out.path().join("b/big.bin")).unwrap(), big());
    assert_eq!(
        std::fs::read(out.path().join("b/hello.txt")).unwrap(),
        HELLO
    );
    assert!(
        !out.path().join("b/HELLO~1.TXT").exists(),
        "the DOS twin is the same file"
    );
}

#[test]
fn extract_refuses_to_overwrite_unless_forced() {
    let img = image();
    let out = TempDir::new();
    std::fs::write(out.path().join("hello.txt"), b"old").unwrap();
    let r = run(&["extract", img.arg(), "\\hello.txt", &out.join("")]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("--force"), "{}", r.stderr);
    assert_eq!(std::fs::read(out.path().join("hello.txt")).unwrap(), b"old");
    no_temp_left(&out);
    let r = run(&[
        "extract",
        img.arg(),
        "\\hello.txt",
        &out.join(""),
        "--force",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(std::fs::read(out.path().join("hello.txt")).unwrap(), HELLO);
    no_temp_left(&out);
}

#[test]
fn extract_over_the_per_file_cap_exits_2_and_leaves_nothing() {
    let img = image();
    let out = TempDir::new();
    let r = run(&[
        "extract",
        img.arg(),
        "\\hello.txt",
        &out.join("o"),
        "--max",
        "9",
    ]);
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains("10 bytes, over the cap of 9"),
        "{}",
        r.stderr
    );
    assert_eq!(r.stderr.lines().count(), 1);
    assert_eq!(out.listing(), ["o/"], "no file, no partial file");
    // The cap is inclusive.
    let r = run(&[
        "extract",
        img.arg(),
        "\\hello.txt",
        &out.join("o"),
        "--max",
        "10",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
}

#[test]
fn extract_caps_the_total_and_the_number_of_files() {
    let img = image();
    let out = TempDir::new();
    // big.bin (2,048) fits; hello.txt (10) would pass 2,050.
    let r = run(&[
        "extract",
        img.arg(),
        "\\",
        &out.join("t"),
        "--max-total",
        "2049",
    ]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("--max-total"), "{}", r.stderr);
    assert!(!out.path().join("t/hello.txt").exists());
    no_temp_left(&out);

    let r = run(&[
        "extract",
        img.arg(),
        "\\",
        &out.join("f"),
        "--max-files",
        "2",
    ]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("--max-files"), "{}", r.stderr);
    no_temp_left(&out);
    // Exactly enough: big.bin, docs, docs/note.txt, hello.txt.
    let r = run(&[
        "extract",
        img.arg(),
        "\\",
        &out.join("g"),
        "--max-files",
        "4",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
}

#[test]
fn extract_keeps_every_hostile_name_inside_the_output_directory() {
    let img = with(Opts {
        hostile: true,
        ..Opts::default()
    });
    let base = TempDir::new();
    let r = run(&["extract", img.arg(), "\\", &base.join("out")]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    // Nothing next to `out`: no `escape.txt`, no `..` effects.
    let top: Vec<String> = std::fs::read_dir(base.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(top, ["out"]);
    let expected = [
        "big.bin",
        "docs/",
        "docs/note.txt",
        "h1/",
        "h1/a_b",
        "h1/a_b~1",
        "h1/a_b~2",
        "h1/a_b~3",
        "h1/a\u{fffd}b",
        "h2/",
        "h2/C_drive",
        "h2/__",
        "h2/_con.txt",
        "h2/_nul",
        "h2/evil_.._.._escape.txt",
        "h2/trail__",
        "hello.txt",
    ];
    let mut got: Vec<String> = base
        .listing()
        .into_iter()
        .filter_map(|e| e.strip_prefix("out/").map(str::to_owned))
        .filter(|e| !e.is_empty())
        .collect();
    got.sort();
    let mut expected: Vec<String> = expected.iter().map(|s| (*s).to_owned()).collect();
    expected.sort();
    assert_eq!(got, expected);
}

#[test]
fn extract_never_follows_reparse_points() {
    let img = with(Opts {
        extras: true,
        ..Opts::default()
    });
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\x", &out.join("o"), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(out.listing(), ["o/", "o/x/", "o/x/ok.txt"]);
    let json = r.out();
    assert!(
        json.contains(r#"{"path":"\\x\\link1","reason":"reparse point"}"#),
        "{json}"
    );
    assert!(
        json.contains(r#"{"path":"\\x\\link2","reason":"reparse point"}"#),
        "{json}"
    );
    // Human mode says so on stderr.
    let r = run(&["extract", img.arg(), "\\x", &out.join("p")]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr.contains("skipped \\x\\link1: reparse point"),
        "{}",
        r.stderr
    );
}

#[test]
fn a_huge_declared_size_is_refused_before_any_work() {
    let img = with(Opts {
        extras: true,
        ..Opts::default()
    });
    let r = run(&["cat", img.arg(), "\\y\\huge.bin"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.stdout, b"");
    assert!(
        r.stderr
            .contains("1099511627776 bytes, over the cap of 67108864"),
        "{}",
        r.stderr
    );
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\y\\huge.bin", &out.join("o")]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("over the cap"), "{}", r.stderr);
    assert_eq!(out.listing(), ["o/"]);
    let r = run(&["stat", img.arg(), "\\y\\huge.bin", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.out().contains(r#""size":1099511627776"#), "{}", r.out());
}

#[test]
fn a_run_list_leaving_the_volume_is_refused_up_front() {
    let img = with(Opts {
        extras: true,
        ..Opts::default()
    });
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\y\\torn.bin", &out.join("o")]);
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains("data run past the volume"),
        "{}",
        r.stderr
    );
    assert_eq!(out.listing(), ["o/"]);
}

#[test]
fn a_file_that_fails_midway_leaves_no_partial_output() {
    let img = with(Opts {
        extras: true,
        ..Opts::default()
    });
    let out = TempDir::new();
    // The stream opens (size 16,384, under the cap) and fails on its first read, after the
    // temporary file exists.
    let r = run(&["extract", img.arg(), "\\y\\bad.lz", &out.join("o")]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
    assert_eq!(out.listing(), ["o/"], "no file and no temporary file");
    let r = run(&["cat", img.arg(), "\\y\\bad.lz"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
}

#[test]
fn directories_nested_past_the_depth_cap_are_refused() {
    let deep = with(Opts {
        deep: 70,
        ..Opts::default()
    });
    let out = TempDir::new();
    let r = run(&["extract", deep.arg(), "\\", &out.join("o")]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("nested deeper than 64"), "{}", r.stderr);

    let shallow = with(Opts {
        deep: 5,
        ..Opts::default()
    });
    let r = run(&["extract", shallow.arg(), "\\", &out.join("p")]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        std::fs::read(out.path().join("p/d/d/d/d/d/leaf.txt")).unwrap(),
        b"leaf"
    );
}

#[test]
fn extract_usage_errors() {
    let img = image();
    for args in [
        vec!["extract", img.arg(), "\\hello.txt"],
        vec!["extract", img.arg(), "\\hello.txt", "o", "p"],
        vec!["extract", img.arg(), "\\", "o", "--max-total"],
        vec!["extract", img.arg(), "\\", "o", "--max-files", "x"],
        vec!["extract", img.arg(), "\\", "o", "--force", "--force"],
        vec!["extract", img.arg(), "\\", "o", "--force=1"],
        vec!["ls", img.arg(), "\\", "--force"],
        vec!["info", img.arg(), "--max-total", "1"],
    ] {
        let r = run(&args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.stderr);
    }
}

#[cfg(not(feature = "image"))]
#[test]
fn vhdx_options_need_the_image_feature() {
    let r = run(&["ls", "--vhdx", "disk.vhdx", "--partition", "1", "\\"]);
    assert_eq!(r.code, 1);
    assert!(r.stderr.contains("`image` feature"), "{}", r.stderr);
}

#[test]
fn partition_needs_vhdx() {
    let img = image();
    let r = run(&["ls", img.arg(), "\\", "--partition", "1"]);
    assert_eq!(r.code, 1, "{}", r.stderr);
}

#[test]
fn a_directory_that_lists_itself_is_copied_once() {
    let img = with(Opts {
        extras: true,
        ..Opts::default()
    });
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\y\\lp", &out.join("o"), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(out.listing(), ["o/", "o/lp/"]);
    let json = r.out();
    // `.` is the directory itself and is dropped quietly; `again` is a loop and is reported.
    assert!(
        json.contains(r#"{"path":"\\y\\lp\\again","reason":"directory loop"}"#),
        "{json}"
    );
    assert!(!json.contains(r"lp\\."), "{json}");
}
