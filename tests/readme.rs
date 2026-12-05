//! The README example is a real file (`examples/read_file.rs`): it is compiled with the examples, run here against a
//! derived image, and the README must contain it verbatim so the two cannot drift apart.

mod common;

#[allow(dead_code)]
#[path = "../examples/read_file.rs"]
mod example;

#[test]
fn the_readme_contains_the_example_verbatim() {
    let readme = include_str!("../README.md").replace("\r\n", "\n");
    let source = include_str!("../examples/read_file.rs").replace("\r\n", "\n");
    assert!(
        readme.contains(source.trim_end()),
        "README.md must show examples/read_file.rs verbatim"
    );
}

#[test]
fn the_example_reads_a_file_from_a_derived_image() {
    let dir = std::env::temp_dir();
    let file = dir.join(format!("ntfskit-readme-{}.img", std::process::id()));
    // A one-byte lead-in proves the offset is honoured.
    let mut bytes = vec![0xEE];
    bytes.extend(common::path_image());
    std::fs::write(&file, &bytes).unwrap();
    let got = example::run(
        file.to_str().unwrap(),
        1,
        r"\windows\SYSTEM32/Config\system",
    );
    let missing = example::run(file.to_str().unwrap(), 1, r"\Windows\Nope");
    let bad_offset = example::run(file.to_str().unwrap(), usize::MAX, "x");
    std::fs::remove_file(&file).unwrap();
    assert_eq!(got.unwrap(), common::SYSTEM_DATA);
    assert_eq!(missing.unwrap_err(), "no such file");
    assert!(bad_offset.is_err());
}
