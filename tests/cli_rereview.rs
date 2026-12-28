//! Findings of the second re-review of `extract`, against the built binary. Derived images only.

#[path = "cli_support/mod.rs"]
mod support;

use support::{Opts, TempDir, TempFile, build, run};

fn with(opts: Opts) -> TempFile {
    TempFile::new(&build(Opts {
        upcase: true,
        ..opts
    }))
}

#[test]
fn a_reparse_point_named_as_the_path_is_skipped_and_reported() {
    let img = with(Opts {
        extras: true,
        ..Opts::default()
    });
    // `link2` has a `$REPARSE_POINT` attribute, `link1` only the flag in its index entry.
    for name in ["link2", "link1"] {
        let out = TempDir::new();
        let r = run(&[
            "extract",
            img.arg(),
            &format!("\\x\\{name}"),
            &out.join("o"),
        ]);
        assert_eq!(r.code, 0, "{name}: {}", r.stderr);
        assert!(
            r.stderr
                .contains(&format!("skipped \\x\\{name}: reparse point")),
            "{name}: {}",
            r.stderr
        );
        assert_eq!(out.listing(), ["o/"], "nothing was written for {name}");
        assert!(r.out().starts_with("extracted 0 files and 0 directories"));
    }
    // JSON carries the skip too, and a plain file beside them still extracts.
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\x\\link2", &out.join("o"), "--json"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(r.out().contains(r#""path":"\\x\\link2""#), "{}", r.out());
    let r = run(&["extract", img.arg(), "\\x\\ok.txt", &out.join("p")]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(out.listing(), ["o/", "p/", "p/ok.txt"]);
}

#[test]
fn a_reparse_point_in_the_middle_of_the_path_still_fails() {
    let img = with(Opts {
        extras: true,
        ..Opts::default()
    });
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\x\\link2\\more", &out.join("o")]);
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("reparse"), "{}", r.stderr);
}

#[test]
fn a_deep_tree_extracts_with_streams() {
    let img = with(Opts {
        deep: 60,
        ..Opts::default()
    });
    let out = TempDir::new();
    let r = run(&["extract", img.arg(), "\\", &out.join("o"), "--streams"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(out.listing().iter().any(|e| e.ends_with("/leaf.txt")));
}
