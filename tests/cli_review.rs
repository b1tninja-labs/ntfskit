//! Hostile volumes against the built binary (see `support::review_fixtures`). Derived, not real.

#[path = "cli_support/mod.rs"]
mod support;

use support::{Opts, Run, TempDir, TempFile, build, run};

fn review() -> TempFile {
    TempFile::new(&build(Opts {
        upcase: true,
        review: true,
        ..Opts::default()
    }))
}

fn read(dir: &TempDir, name: &str) -> String {
    std::fs::read_to_string(dir.path().join(name)).unwrap()
}

/// Whether the file system of the temp directory gives long names an 8.3 alias.
fn host_makes_short_names() -> bool {
    let dir = TempDir::new();
    std::fs::write(dir.path().join("probefilename.txt"), b"x").unwrap();
    dir.path().join("PROBEF~1.TXT").exists()
}

/// End to end only where the host has 8.3 names; elsewhere the two names are simply distinct.
/// `extract.rs` tests the decision itself on every host.
///
/// Whether a *file* gets an alias depends on how it was published: a rename gives one, a hard link
/// (used without `--force`) need not. So the file that wants the alias keeps its name or takes `~1`,
/// and what must hold either way is that both contents are there, each in a file of its own.
/// Directories always get the alias on such a host.
#[test]
fn an_8_3_alias_never_reaches_another_entry() {
    let aliases = host_makes_short_names();
    if !aliases {
        eprintln!("no 8.3 names on this host: the alias case is not exercised end to end");
    }
    let dir = if aliases { "LONGDI~1~1" } else { "LONGDI~1" };
    let img = review();
    let check = |out: &TempDir, r: &Run| {
        assert_eq!(r.code, 0, "{}", r.stderr);
        let listing = out.listing();
        let suffixed = "o/al8/LONGFI~1.TXT~1";
        let file = if aliases && listing.iter().any(|p| p == suffixed) {
            suffixed
        } else {
            "o/al8/LONGFI~1.TXT"
        };
        let mut expected = vec![
            "o/".to_owned(),
            "o/al8/".to_owned(),
            "o/al8/longfilename.txt".to_owned(),
            file.to_owned(),
            "o/al8/longdirectoryname/".to_owned(),
            "o/al8/longdirectoryname/one.txt".to_owned(),
            format!("o/al8/{dir}/"),
            format!("o/al8/{dir}/two.txt"),
        ];
        expected.sort();
        assert_eq!(listing, expected);
        assert_eq!(read(out, "o/al8/longfilename.txt"), "first");
        assert_eq!(read(out, file), "second");
    };
    let out = TempDir::new();
    let args = ["extract", img.arg(), "\\al8", &out.join("o")];
    check(&out, &run(&args));
    // Again over what is there.
    check(&out, &run(&[args.as_slice(), &["--force"]].concat()));
    // `--force` from the start publishes by rename, so the first file does take the alias.
    let out = TempDir::new();
    let args = ["extract", img.arg(), "\\al8", &out.join("o"), "--force"];
    check(&out, &run(&args));
}

#[test]
fn a_dos_name_without_a_twin_is_listed_and_extracted() {
    let img = review();
    let r = run(&["ls", img.arg(), "\\dos"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let out = r.out();
    assert!(out.contains("ONLY~1.TXT\n"), "{out}");
    assert!(out.contains("long name.txt\n"), "{out}");
    assert!(!out.contains("LONGNA~1"), "{out}");
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\dos", &out.join("o")]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        out.listing(),
        ["o/", "o/dos/", "o/dos/ONLY~1.TXT", "o/dos/long name.txt"]
    );
    assert_eq!(read(&out, "o/dos/ONLY~1.TXT"), "only");
}

fn assert_printable(what: &str, text: &str) {
    for c in text.chars() {
        let unsafe_char = (c.is_control() && c != '\n')
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        assert!(!unsafe_char, "{what}: {c:?} in {text:?}");
    }
}

#[test]
fn volume_names_cannot_write_to_the_terminal() {
    let img = review();
    let shown = r"a\u{1b}[2J\u{202e}b\u{9b}.txt";
    let ls = run(&["ls", img.arg(), "\\esc"]);
    assert_eq!(ls.code, 0, "{}", ls.stderr);
    assert!(ls.out().contains(shown), "{}", ls.out());
    assert_printable("ls", &ls.out());

    let path = format!("\\esc\\{}", support::ESC_NAME);
    let stat = run(&["stat", img.arg(), &path]);
    assert_eq!(stat.code, 0, "{}", stat.stderr);
    for expected in [
        format!("win32 {shown}\n"),
        r"s\u{1b}\u{202e}t: 6 bytes".to_owned(),
    ] {
        assert!(stat.out().contains(&expected), "{expected}: {}", stat.out());
    }
    assert_printable("stat", &stat.out());

    // Skip lines (the reparse point, and both entries over a cap of 1) and the last line.
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\esc", &out.join("o"), "--max", "1"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr
            .contains(r"skipped \esc\r\u{1b}\u{202e}: reparse point"),
        "{}",
        r.stderr
    );
    assert!(r.stderr.contains(shown), "{}", r.stderr);
    assert_printable("extract stderr", &r.stderr);
    assert_printable("extract stdout", &r.out());

    // An error message that repeats a name.
    let r = run(&["cat", img.arg(), "\\esc\\\u{1b}]0;x\u{7}"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains(r"\u{1b}]0;x\u{7}"), "{}", r.stderr);
    assert_printable("error", &r.stderr);

    for args in [
        vec!["ls", img.arg(), "\\esc", "--json"],
        vec!["stat", img.arg(), &path, "--json"],
    ] {
        let r = run(&args);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert!(r.out().contains(r"\u202e"), "{}", r.out());
        assert_printable("json", &r.out());
    }

    // File names on the host hold none of them either.
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\esc", &out.join("o"), "--streams"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        out.listing(),
        [
            "o/",
            "o/esc/",
            "o/esc/a_[2J_b_.txt",
            "o/esc/a_[2J_b_.txt~s__t"
        ]
    );
}

#[test]
fn a_reparse_point_named_only_in_an_attribute_list_is_not_followed() {
    let img = review();
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\rp", &out.join("o")]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr.contains("skipped \\rp\\listed: reparse point"),
        "{}",
        r.stderr
    );
    assert_eq!(out.listing(), ["o/", "o/rp/", "o/rp/ok.txt"]);
}

#[test]
fn one_bad_entry_does_not_stop_the_rest() {
    let img = review();
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\bad", &out.join("o")]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(read(&out, "o/bad/z.txt"), "fine");
    // No partial file and no temporary file; the unlistable directory was made before it failed.
    assert_eq!(
        out.listing(),
        ["o/", "o/bad/", "o/bad/baddir/", "o/bad/z.txt"]
    );
    for name in [
        "a.lz",
        "b.lz",
        "baddir",
        "enc.bin",
        "torn.bin",
        "unreadable.bin",
    ] {
        assert!(
            r.stderr.contains(&format!("skipped \\bad\\{name}: ")),
            "{name}: {}",
            r.stderr
        );
    }
    assert!(
        r.stderr
            .contains("skipped \\bad\\unreadable.bin: record unreadable: "),
        "{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("6 entries could not be extracted"),
        "{}",
        r.stderr
    );
    assert!(
        r.out()
            .starts_with("extracted 1 files and 2 directories (4 bytes) to ")
    );

    // Over the per-file cap is one more bad entry, not the end.
    let r = run(&[
        "extract",
        img.arg(),
        "\\bad",
        &out.join("p"),
        "--max",
        "100",
        "--json",
    ]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.out().contains("over the cap of 100"), "{}", r.out());
    assert_eq!(read(&out, "p/bad/z.txt"), "fine");
}

/// `a.lz` and `b.lz` each write 1 MiB before they fail: that counts, or a volume of such files
/// could make `extract` write without end.
#[test]
fn what_failed_copies_wrote_counts_against_the_total() {
    let img = review();
    let out = TempDir::new();
    let r = run(&[
        "extract",
        img.arg(),
        "\\bad",
        &out.join("o"),
        "--max-total",
        "1500000",
    ]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("--max-total"), "{}", r.stderr);
    assert!(!out.path().join("o/bad/z.txt").exists(), "a hard stop");
    assert!(out.listing().iter().all(|e| !e.contains(".ntfskit-tmp")));
}

#[test]
fn the_skipped_list_is_bounded() {
    let img = TempFile::new(&build(Opts {
        fan: true,
        ..Opts::default()
    }));
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\fan", &out.join("o"), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let json = r.out();
    assert_eq!(json.matches(r#""reason":"reparse point""#).count(), 10_000);
    assert!(json.contains(r#""skipped_omitted":2800}"#));
    let r = run(&["extract", img.arg(), "\\fan", &out.join("p")]);
    assert_eq!(r.code, 0);
    assert_eq!(r.stderr.matches(": reparse point\n").count(), 10_000);
    assert!(
        r.stderr
            .contains("ntfskit: 2800 more skipped entries not listed\n")
    );
}

fn gaps() -> TempFile {
    TempFile::new(&build(Opts {
        gaps: true,
        ..Opts::default()
    }))
}

/// The other entries are extracted and the run exits 2.
fn assert_one_entry_missing(dir: &str, name: &str, reason: &str) {
    let img = gaps();
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), &format!("\\{dir}"), &out.join("o")]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr
            .contains(&format!("skipped \\{dir}\\{name}: {reason}\n")),
        "{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("1 entries could not be extracted"),
        "{}",
        r.stderr
    );
    assert_eq!(
        out.listing(),
        [
            "o/".to_owned(),
            format!("o/{dir}/"),
            format!("o/{dir}/ok.txt")
        ]
    );
}

#[test]
fn a_stale_file_reference_fails_the_run() {
    assert_one_entry_missing("stale", "old.txt", "stale file reference");
}

#[test]
fn a_record_not_in_use_fails_the_run() {
    assert_one_entry_missing("free", "freed.txt", "record not in use");
}

#[test]
fn stat_lists_a_dos_name_that_has_no_twin_under_its_parent() {
    let img = gaps();
    for (path, json, text) in [
        (
            "\\LONE~1.TXT",
            r#""names":[{"parent":5,"namespace":"dos","name":"LONE~1.TXT"}],"#,
            "names: 1\n  parent 5 dos LONE~1.TXT\n",
        ),
        // The twin in `docs` is left out; the DOS name in the root has none there.
        (
            "\\DOSONL~1.TXT",
            r#""names":[{"parent":5,"namespace":"dos","name":"DOSONL~1.TXT"},{"parent":8,"namespace":"win32","name":"other.txt"}],"#,
            "names: 2\n  parent 5 dos DOSONL~1.TXT\n  parent 8 win32 other.txt\n",
        ),
    ] {
        let r = run(&["stat", img.arg(), path, "--json"]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert!(r.out().contains(json), "{}", r.out());
        let r = run(&["stat", img.arg(), path]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert!(r.out().contains(text), "{}", r.out());
    }
}
