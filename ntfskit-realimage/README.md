# ntfskit-realimage

Checks `ntfskit` against a real Windows volume: VHDX (`vhdkit`) -> GPT (`diskkit`) -> NTFS (`ntfskit`) -> a file's first
bytes. Not part of the `ntfskit` gates: it needs `../../vhdkit` and `../../diskkit` checked out beside this repository.

    $env:NTFSKIT_REAL_IMAGE = "D:\path\to\windows.vhdx"
    cargo test --manifest-path ntfskit-realimage/Cargo.toml -- --nocapture

The image is opened read-only through positioned reads, never mounted, never copied, and no file content is printed or
stored: the test prints structure facts (sizes, offsets, attribute types) and a pass/fail for a four-byte signature. The
facts it observed are recorded in `docs/sources.md` ("Real-volume check").
