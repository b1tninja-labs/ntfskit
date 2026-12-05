//! A counting global allocator for testing ntfskit's hostile-input stance (PLAN.md; ROADMAP row
//! `ntfs.hostile.alloc`). The ntfskit crate forbids `unsafe`, and a `GlobalAlloc` impl needs it, so
//! the impl lives here, in a separate non-published crate, in exactly one file.
//!
//! This crate is its own workspace and is not part of the root gates. Run it from this directory:
//!
//! ```text
//! cargo test                      # the probe and the unsafe-scope check
//! cargo test -- --nocapture       # also prints the table: one row per case with its measured sizes
//! cargo fmt --check
//! cargo clippy --all-targets -- -D warnings
//! ```
//!
//! The cases are the table in `../tests/crafted/mod.rs`, the same table `../tests/hostile.rs` runs
//! for its errors; this crate adds the allocation bounds.

pub mod counting_alloc;
