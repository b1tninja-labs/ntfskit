# Contributing to ntfskit

1. Install Rust with `rustup`; `rust-toolchain.toml` selects the stable channel and the components.
2. Make a change with a test that fails without it.
3. Run the four commands in `AGENTS.md`. CI runs the same ones.
4. Keep commits small, with a message that says why. Open a pull request against `main`.

Compatibility: the crate builds on Rust 1.85 and newer. A change that needs a newer compiler is a
breaking decision recorded in `docs/msrv.md`, not a drive-by.

## Rules specific to this project

- **No normative NTFS specification exists.** A layout may only be added or changed with its source recorded in
  `docs/sources.md` (document and section). Take facts from the secondary documents, not their prose, and never
  copy code from other NTFS implementations. The Microsoft Open Specifications are normative only for what they
  actually state (and LZNT1, [MS-XCA] 2.5).
- Call a layout "confirmed" only where `docs/sources.md` "Real-volume check" says a real volume showed it. A real-volume
  finding that contradicts a document is recorded in `docs/sources.md`.
- A row in `ROADMAP.md` becomes `[ok]` only when its tests exist and each was seen to fail once with the behaviour
  deliberately broken (then reverted). As `AGENTS.md` puts it, "A test that cannot fail is not a test". Say in the
  row that the vectors are derived.
- No dependency without saying why in the commit message. No `unsafe` in the crate (`unsafe_code = "forbid"`);
  the allocation probe in `ntfskit-allocprobe/` is the single exception.
- Write scratch output outside the repository, and stage files by name rather than with `git add -A`.
- `AGENTS.md` says "Commit messages carry no AI attribution trailer." That file is written for automated agents;
  for everyone the practical rule is the same: a commit message describes the change and carries no tool-generated
  trailer.
