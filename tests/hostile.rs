//! Stubs for the `hostile` rows of `ROADMAP.md`. Each is `#[ignore]`d until its row is built: fill in, never delete.

#[test]
#[ignore = "ntfs.hostile.alloc: not built (M5)"]
fn crafted_counts_and_lengths_error_without_allocating() {}

#[test]
#[ignore = "ntfs.hostile.truncate: not built (M5)"]
fn truncation_and_bitflip_sweep_never_panics() {}

#[test]
fn core_has_no_io_and_no_unsafe() {
    // The crate is `no_std`; this also greps `src/` for I/O, clock, randomness and `unsafe`.
    let banned = [
        "std::fs",
        "std::net",
        "std::io",
        "std::time",
        "SystemTime",
        "Instant::now",
        "rand::",
        "getrandom",
        "unsafe ",
        "unsafe{",
    ];
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            files += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            for line in text.lines() {
                let code = line.split("//").next().unwrap_or("");
                for b in banned {
                    assert!(!code.contains(b), "{}: `{b}` in `{line}`", path.display());
                }
            }
        }
    }
    assert!(files >= 10);
    let lib = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs"),
    )
    .unwrap();
    assert!(lib.contains("#![no_std]"));
}

#[test]
#[ignore = "ntfs.noio: not built (M5)"]
fn dirty_volume_is_reported_not_replayed() {}
