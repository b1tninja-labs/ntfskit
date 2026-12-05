# ntfskit-allocprobe

Test-only probe for `ntfskit` (ROADMAP row `ntfs.hostile.alloc`). It holds the one `unsafe` item the
project needs, a counting `#[global_allocator]` (`src/counting_alloc.rs`), because `ntfskit` itself
forbids `unsafe`. It is its own workspace (`[workspace]` in `Cargo.toml`), is never published and is
not part of the root gates.

    cd ntfskit-allocprobe
    cargo test                    # the probe, and the check that `unsafe` stays in one file
    cargo test -- --nocapture     # also prints the table: largest single allocation and peak per case
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings

The cases are the table in `../tests/crafted/mod.rs`, shared with `../tests/hostile.rs` (which checks
each case ends in the expected error). Each case has a cap on the largest single allocation and on the
peak of live bytes; a case whose field sized an allocation before it was checked exceeds its cap.
