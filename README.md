# ntfskit

Read-only, sans-I/O NTFS volume reader: files and directories out of a volume, built for reading registry hives from Windows images

Status: scaffold. Nothing here is implemented beyond `name()`.

## Use

    cargo add ntfskit    # after the first publish; the name is not yet reserved
    cargo run

## Develop

    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    cargo doc --no-deps

Minimum supported Rust version: 1.85 (see `docs/msrv.md`). Contributing: `CONTRIBUTING.md`.
