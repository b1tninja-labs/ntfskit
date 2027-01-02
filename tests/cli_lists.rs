//! `stat` through an `$ATTRIBUTE_LIST`, and `extract --streams`, on derived images (see
//! `support`). Derived, not real.

#[path = "cli_support/mod.rs"]
mod support;

use support::{Opts, TempDir, TempFile, build, run};

fn with(opts: Opts) -> TempFile {
    TempFile::new(&build(Opts {
        upcase: true,
        ..opts
    }))
}

fn lists() -> TempFile {
    with(Opts {
        lists: true,
        ..Opts::default()
    })
}

fn ads() -> TempFile {
    with(Opts {
        ads: true,
        ..Opts::default()
    })
}

fn many(count: u32) -> TempFile {
    with(Opts {
        many_links: count,
        ..Opts::default()
    })
}

fn read(dir: &TempDir, name: &str) -> Vec<u8> {
    std::fs::read(dir.path().join(name)).unwrap()
}

// ---- stat through an attribute list -------------------------------------------------------------

#[test]
fn stat_reports_names_times_and_streams_from_extension_records() {
    let img = lists();
    let r = run(&["stat", img.arg(), "\\al\\linked.txt", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    for expected in [
        r#""times":{"created":{"raw":116444736000000000,"#,
        // Both names, and not the DOS one.
        r#""names":[{"parent":50,"namespace":"win32","name":"linked.txt"},{"parent":8,"namespace":"win32","name":"other.txt"}],"#,
        r#"{"name":"","resident":true,"size":9,"#,
        r#"{"name":"far","resident":true,"size":8,"#,
        // Two extents in two records are one stream.
        r#"{"name":"split","resident":false,"size":2048,"allocated":2048,"compressed":false,"sparse":false,"encrypted":false}]}"#,
    ] {
        assert!(out.contains(expected), "missing {expected} in:\n{out}");
    }
    assert_eq!(out.matches(r#""name":"split""#).count(), 1, "{out}");
    let r = run(&["stat", img.arg(), "\\al\\linked.txt"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    assert!(out.contains("names: 2\n"), "{out}");
    assert!(out.contains("data streams: 3\n"), "{out}");
}

#[test]
fn stat_refuses_a_bad_extension_record() {
    let img = lists();
    for (name, message) in [
        ("notinuse", "extension record is not in use"),
        ("wrongbase", "names another base record"),
        ("oldbase", "stale file reference"),
        ("staleentry", "stale file reference"),
        ("missing", "not in its record"),
        ("nohead", "no extent starting at VCN 0"),
    ] {
        let r = run(&["stat", img.arg(), &format!("\\al\\{name}.txt")]);
        assert_eq!(r.code, 2, "{name}: {}{}", r.stderr, r.out());
        assert!(r.stderr.contains(message), "{name}: {}", r.stderr);
        assert_eq!(r.stdout, b"", "{name}");
    }
}

#[test]
fn stat_caps_the_attribute_list_size() {
    let img = lists();
    let r = run(&["stat", img.arg(), "\\al\\biglist.txt"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("attribute list size"), "{}", r.stderr);
}

#[test]
fn stat_reads_at_most_64_extension_records() {
    let img = many(64);
    let r = run(&["stat", img.arg(), "\\many.txt"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.out().contains("names: 64\n"), "{}", r.out());
    assert!(r.out().contains("parent 5 win32 link63\n"), "{}", r.out());

    let img = many(65);
    let r = run(&["stat", img.arg(), "\\many.txt"]);
    assert_eq!(r.code, 2, "{}", r.out());
    assert!(r.stderr.contains("extension records"), "{}", r.stderr);
    // `extract --streams` wants no names, so those records are not read and do not count.
    let out = TempDir::new();
    let r = run(&[
        "extract",
        img.arg(),
        "\\many.txt",
        &out.join("o"),
        "--streams",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(out.listing(), ["o/", "o/many.txt"]);
}

#[test]
fn stat_reports_a_stream_whose_name_is_not_utf16() {
    let img = ads();
    let r = run(&["stat", img.arg(), "\\s\\f"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.out().contains("  u\u{fffd}: 4 bytes, resident\n"),
        "{}",
        r.out()
    );
    let r = run(&["stat", img.arg(), "\\s\\f", "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.out()
            .contains("{\"name\":\"u\u{fffd}\",\"resident\":true,\"size\":4,"),
        "{}",
        r.out()
    );
}

/// Streams that print alike are opened by their own units and get distinct files.
#[test]
fn streams_whose_names_print_alike_are_told_apart() {
    let img = TempFile::new(&build(Opts {
        surrogates: true,
        ..Opts::default()
    }));
    let r = run(&["stat", img.arg(), "\\sur"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.out().matches("  u\u{fffd}: 4 bytes, resident\n").count(),
        3,
        "{}",
        r.out()
    );
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\sur", &out.join("o"), "--streams"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        out.listing(),
        [
            "o/",
            "o/sur",
            "o/sur~u\u{fffd}",
            "o/sur~u\u{fffd}~1",
            "o/sur~u\u{fffd}~2"
        ]
    );
    assert_eq!(read(&out, "o/sur~u\u{fffd}"), b"high");
    assert_eq!(read(&out, "o/sur~u\u{fffd}~1"), b"low!");
    assert_eq!(read(&out, "o/sur~u\u{fffd}~2"), b"real");
}

/// A Windows command line is UTF-16, so `--stream` can name an unpaired surrogate there.
#[cfg(windows)]
#[test]
fn cat_takes_a_stream_name_with_an_unpaired_surrogate() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt as _;

    let img = TempFile::new(&build(Opts {
        surrogates: true,
        ..Opts::default()
    }));
    let cat = |unit: u16| {
        std::process::Command::new(env!("CARGO_BIN_EXE_ntfskit"))
            .args(["cat", img.arg(), "\\sur", "--stream"])
            .arg(OsString::from_wide(&[u16::from(b'u'), unit]))
            .output()
            .unwrap()
    };
    for (unit, body) in [(0xD800, "high"), (0xDC00, "low!"), (0xFFFD, "real")] {
        let r = cat(unit);
        assert_eq!(r.status.code(), Some(0), "{unit:#x}");
        assert_eq!(r.stdout, body.as_bytes(), "{unit:#x}");
    }
    let r = cat(0xDBFF);
    assert_eq!(r.status.code(), Some(2));
    assert_eq!(r.stdout, b"");
    let stderr = String::from_utf8_lossy(&r.stderr);
    assert!(
        stderr.contains("no data stream named u\u{fffd}"),
        "{stderr}"
    );
}

// ---- extract --streams --------------------------------------------------------------------------

#[test]
fn extract_leaves_named_streams_alone_by_default() {
    let img = ads();
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\s", &out.join("o")]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        out.listing(),
        ["o/", "o/s/", "o/s/d/", "o/s/f", "o/s/f~C_x"]
    );
}

#[test]
fn extract_streams_writes_sanitized_files_inside_the_output_directory() {
    let img = ads();
    let base = TempDir::new();
    let r = run(&[
        "extract",
        img.arg(),
        "\\s",
        &base.join("o"),
        "--streams",
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let mut expected = vec![
        "o/",
        "o/s/",
        "o/s/d/",
        "o/s/d~dirads",
        "o/s/f",
        "o/s/f~C_x",
        "o/s/f~C_x~1",
        "o/s/f~__",
        "o/s/f~a_b_.._.._escape",
        "o/s/f~big",
        "o/s/f~nul",
        "o/s/f~q_",
        "o/s/f~q_~1",
        "o/s/f~trail__",
        "o/s/f~u\u{fffd}",
        "o/s/f~z_z",
    ];
    expected.sort_unstable();
    assert_eq!(base.listing(), expected);
    // The real file keeps its name; the stream that collides with it takes the suffix.
    assert_eq!(read(&base, "o/s/f~C_x"), b"real");
    assert_eq!(read(&base, "o/s/f~C_x~1"), b"C:x");
    assert_eq!(read(&base, "o/s/f"), b"main");
    assert_eq!(read(&base, "o/s/d~dirads"), b"on a directory");
    // The name that is not UTF-16 (an unpaired surrogate) is U+FFFD in the host name.
    assert_eq!(read(&base, "o/s/f~u\u{fffd}"), b"lone");
    let json = r.out();
    assert!(
        json.contains(r#""files":2,"streams":11,"directories":2,"#),
        "{json}"
    );
    assert!(json.contains(r#""skipped":[],"#), "{json}");
}

#[test]
fn extract_streams_reaches_extension_records() {
    let img = lists();
    let out = TempDir::new();
    let r = run(&[
        "extract",
        img.arg(),
        "\\al\\linked.txt",
        &out.join("o"),
        "--streams",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.out()
            .starts_with("extracted 1 files, 2 named streams and 0 directories (2065 bytes) to "),
        "{}",
        r.out()
    );
    assert_eq!(
        out.listing(),
        [
            "o/",
            "o/linked.txt",
            "o/linked.txt~far",
            "o/linked.txt~split"
        ]
    );
    assert_eq!(read(&out, "o/linked.txt~far"), b"far away");
    let split = read(&out, "o/linked.txt~split");
    assert_eq!(split, [[b'A'; 1024], [b'B'; 1024]].concat());
}

#[test]
fn extract_streams_of_the_root_and_of_a_single_directory() {
    let img = ads();
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\", &out.join("r"), "--streams"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(read(&out, "r/~rs"), b"root stream");
    let r = run(&["extract", img.arg(), "\\s\\d", &out.join("d"), "--streams"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(read(&out, "d/d~dirads"), b"on a directory");
}

#[test]
fn extract_streams_are_under_the_caps() {
    let img = ads();
    let out = TempDir::new();
    let args = |target: &str, flag: &str, value: &str| {
        run(&[
            "extract",
            img.arg(),
            "\\s",
            &out.join(target),
            "--streams",
            flag,
            value,
        ])
    };
    let no_partial = |target: &str| {
        assert!(!out.path().join(target).join("s/f~big").exists());
        for entry in out.listing() {
            assert!(!entry.contains(".ntfskit-tmp"), "left behind: {entry}");
        }
    };
    // Every unnamed stream fits 99 bytes; the stream `big` (100 bytes) does not.
    let r = args("a", "--max", "99");
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("\\s\\f:big: 100 bytes"), "{}", r.stderr);
    no_partial("a");
    // s, d, f and f~C_x are 4 entries; the streams make 15.
    let r = args("b", "--max-files", "14");
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("--max-files"), "{}", r.stderr);
    let r = args("c", "--max-files", "15");
    assert_eq!(r.code, 0, "{}", r.stderr);
    // Stream bytes count in the total: 8 unnamed, 14 on the directory, 142 on `f`.
    let r = args("d", "--max-total", "163");
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("--max-total"), "{}", r.stderr);
    let r = args("e", "--max-total", "164");
    assert_eq!(r.code, 0, "{}", r.stderr);
}

#[test]
fn extract_streams_never_overwrites_without_force() {
    let img = lists();
    let out = TempDir::new();
    std::fs::write(out.path().join("linked.txt~far"), b"old").unwrap();
    let args = [
        "extract",
        img.arg(),
        "\\al\\linked.txt",
        &out.join(""),
        "--streams",
    ];
    let r = run(&args);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("--force"), "{}", r.stderr);
    assert_eq!(read(&out, "linked.txt~far"), b"old");
    let r = run(&[args.as_slice(), &["--force"]].concat());
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(read(&out, "linked.txt~far"), b"far away");
}

#[test]
fn streams_is_an_extract_option() {
    let img = ads();
    assert_eq!(run(&["ls", img.arg(), "\\", "--streams"]).code, 1);
    assert_eq!(run(&["stat", img.arg(), "\\", "--streams"]).code, 1);
}
