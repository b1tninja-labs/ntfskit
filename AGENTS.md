# Instructions for coding agents

`ntfskit` is a Rust crate (edition 2024, MSRV 1.85): a read-only, sans-I/O NTFS volume reader, built so a consumer can
read a registry hive from a Windows VM image (`vhdkit` -> `diskkit` -> `ntfskit` -> file bytes -> `winhive`). The stack
layout and owner decisions are in `D:\code\diskkit\PLAN.md`. Read `docs/layout.md` before adding modules,
`docs/sources.md` for what the specification spine is (and is not) and `ROADMAP.md` for the obligation matrix. M0 (documents) is done and
the reader for M1 to M5 exists (boot, record, fix-ups, attributes, runs, index nodes, LZNT1, `volume`, `dir`, `path`), built from the secondary
sources with derived vectors; one real Windows volume was read on 2026-12-05 through `tests/real_*.rs` (feature `image`, env-gated; once a separate harness; they read read-only, never copies or prints file contents) and
`docs/sources.md` "Real-volume check" says which layouts it confirmed. `ROADMAP.md` says which rows are `[ok]` and which are open.

## Commands

Run these from this directory; all four must pass before a change is done.

    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    cargo doc --no-deps

The command-line program (`src/bin/ntfskit/`, features `cli` and `image`) is only built with its feature, so also run
`cargo clippy --all-targets --features image -- -D warnings` and `cargo test --features image` after a change to it or to the
library's API.

## Invariants

- `unsafe` is forbidden by the lint table in `Cargo.toml`; do not relax it to make something compile.
- Never run `cargo fmt` or `cargo clippy --fix` outside this directory.
- Do not raise `rust-version` without updating `clippy.toml`, `docs/msrv.md` and CI together.
- Do not add a dependency without saying why in the commit message.
- Write scratch output outside the repository; `git add -A` will commit it.
- A test that cannot fail is not a test: break the code once, watch it fail, revert.
- Commit messages carry no AI attribution trailer.
- **There is no normative specification of the NTFS on-disk format.** Microsoft publishes none; [MS-FSCC], [MS-FSA]
  and [MS-DTYP] give names, API flag values and the file ID split, not layouts or type codes. Every layout is anchored on
  secondary documentation (libfsntfs, Linux-NTFS), and its `ROADMAP.md` row says `[secondary]`. Never state an offset,
  size, type code or record number from memory, and never cite a secondary document as if it were normative: cite its
  id and section from `docs/sources.md` in the same change as the row that uses it.
- A layout is "confirmed" only where `docs/sources.md` "Real-volume check" says a real volume showed it (one volume, 512-byte
  sectors so far); everything else is derived from the secondary text and its test says so. The secondary documents disagree in places (`docs/sources.md`,
  "Reading notes"): settle a conflict by observation, record the answer there, never by picking one silently.
- Third-party NTFS implementations (NTFS-3G, Linux `fs/ntfs3`, libfsntfs code) may be read to resolve a doubt, with the
  file and the finding recorded in `docs/sources.md`; they are never wrapped, linked or copied from. The format documents
  are GNU FDL: facts (offsets, sizes) are used, prose is not copied.
- Read-only and sans-I/O: the caller supplies bytes; the crate never writes a volume, never replays `$LogFile`, never
  restores fix-ups in the caller's buffer. No length, count or offset from the volume sizes an allocation or a loop before
  it is checked against the volume and a cap.
- `ROADMAP.md` rows are `Status | Obligation | Anchor | Test`; a row is `[ok]` only when its tests exist and were shown
  to fail once. Tests for unbuilt rows are `#[ignore]` stubs under `tests/` whose reason names the row id: fill in, never
  delete. Do not register the crate in `projecthub` or `PORTFOLIO.md`; the coordinator does that.
