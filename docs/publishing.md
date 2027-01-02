# Publishing to crates.io

`ntfskit` 0.1.0 and `ntfskit-cli` 0.1.0 were published on 2026-12-05 (checked against the crates.io API on 2026-12-13).
Later releases of `ntfskit` (0.1.1, 0.1.2, 0.2.0) went through
Trusted Publishing. This page records the first publish and describes how a release is made. Adapted from the rdpkit page of the same name.

Source for the Trusted Publishing facts below: the crates.io page <https://crates.io/docs/trusted-publishing> as
summarised in rdpkit's `docs/publishing.md` (read 2026-12-05 there; RFC 3691 is the design). Re-read it before relying on
a detail, since crates.io changes.

## What Trusted Publishing is

A GitHub Actions workflow proves its identity to crates.io with an OpenID Connect token, and crates.io hands back a
publish token that expires after 30 minutes. No long-lived API token is stored in the repository. crates.io checks the
repository owner, the repository name, the workflow file name and, optionally, a GitHub environment.

## What is publishable, and what never is

| Crate | Path | Publish |
|---|---|---|
| `ntfskit` | repository root | **Yes.** No dependencies by default; features `cli` and `image` (`vhdkit`, `diskkit`). |
| `ntfskit-allocprobe` | `ntfskit-allocprobe/` | **Never.** It contains the one `unsafe` (a counting global allocator) and stays `publish = false` permanently. |

`ntfskit-cli` was a second published crate up to 0.1.2 and gets no further releases. The sections below about earlier
releases name it, and the layout they describe, as they were then.

The allocation probe is its own workspace root, so the root gates never build it. The root `Cargo.toml` uses an
`include` allow-list, so none of its files (nor `.claude/` nor `.github/`) ship inside the `ntfskit` package.

## The first publish (done 2026-12-05)

- `publish = false` was removed from the library, then from the CLI, on the owner's instruction.
- crates.io shows `vhdkit` 0.1.0, `ntfskit` 0.1.0 and `diskkit` 0.1.0 published that day, and `ntfskit-cli` 0.1.0 after
  them. So the CLI kept its `image` feature.
- Neither `ntfskit` nor `ntfskit-cli` carries Trusted Publishing data for 0.1.0, as expected of a first publish, which
  needs an API token. No `v0.1.0` tag was pushed. **Do not push one now**: `release.yml` would try to publish a version
  that already exists.
- The published 0.1.0 packages carry the README and documents as they were then, which still say "not published". A
  published version cannot be changed; the next release replaces them.

Dependencies, as published in 0.1.0:

- `ntfskit` (root): no dependencies at all.
- `ntfskit-cli`: `ntfskit = { path = "..", version = "0.1.0" }`, and the optional `image` feature's
  `vhdkit = { path = "../../vhdkit", version = "0.1.0", optional = true }` and `diskkit = { path = "../../diskkit",
  version = "0.1.0", optional = true }`. Cargo drops `path` on publish and uses `version`.

Since then the repository has dropped the two sibling paths: `vhdkit` and `diskkit` are plain registry requirements
(`vhdkit` `version = "0.1.0"`, `diskkit` `version = "0.2.0"`; the published `ntfskit` 0.2.0 asks for `diskkit` 0.1.0), and
there is no path dependency.

## What was checked before publishing (2026-12-05)

- `ntfskit`: `cargo package -p ntfskit --allow-dirty` packaged 54 files (530 KiB, 142 KiB compressed) and verified
  (it compiled the extracted crate). `Cargo.toml` carries an `include` allow-list, so a new file never ships by accident.
  Shipped: `src/**`, `tests/**`, `examples/**`, `README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `LICENSE`, `PLAN.md`,
  `ROADMAP.md`, `docs/layout.md`, `docs/msrv.md`, `docs/sources.md`, `docs/publishing.md` and the tool configuration, plus
  `Cargo.toml`, `Cargo.lock` and cargo's own metadata. Not shipped: `AGENTS.md`, `.github/`, `.claude/`, `target/`, and the
  three extra crates. No disk image, capture, file extracted from the Windows image, credential or anything from
  `D:\hyperv` was in the repository or in the list (the tests build their images in code; the real-volume harness reads a
  file named by an environment variable that is not stored anywhere).
- `ntfskit-cli`: `cargo package --list` was clean (`Cargo.toml`, `Cargo.lock`, `LICENSE`, `README.md`, `src/*.rs`,
  `tests/*.rs`, `tests/support/mod.rs`, tool configuration).
- Specification-derived data that ships: a 59-byte test vector from the [MS-XCA] section 3.3 example, in
  `tests/lznt1.rs`, with its expansion; no specification prose (`docs/sources.md` states facts and cites sections).
- `docs/sources.md` and `ROADMAP.md` describe facts from two GFDL documents (libfsntfs, Linux-NTFS). Facts (offsets,
  sizes) are used and prose is not copied.

## Setup for Trusted Publishing

- GitHub environment `release` in `b1tninja-labs/ntfskit`: exists (seen 2027-01-01), with a required reviewer and a
  deployment policy allowing `v*` tags.
- crates.io Trusted Publisher entry for `ntfskit`: repository owner `b1tninja-labs`, repository `ntfskit`, workflow
  filename `release.yml`, environment `release`. 0.1.1, 0.1.2 and 0.2.0 were published through it (crates.io records the
  GitHub run for each).

## The next release

**0.1.1 was published on 2026-12-14** (UTC): the owner pushed the `v0.1.1` tag (at `a8fa9a8`), `release.yml` ran for
the first time, the `release` environment was approved and both `ntfskit` and `ntfskit-cli` 0.1.1 are on crates.io
through Trusted Publishing. `ntfskit` 0.1.2 (with `ntfskit-cli` 0.1.2, its last release) and 0.2.0 followed, both published
on 2026-12-29 (UTC) from tags that the `ci` `release` job created. `CHANGELOG.md` lists what is not yet released.

1. Bump `version` in `Cargo.toml`, update `CHANGELOG.md` and commit the lock files.
2. Commit and push `main`. When every `ci` job passes, its `release` job (`.github/scripts/start-release.sh`) sees a
   version that is not on crates.io, tags the commit `v<version>` and starts `release.yml` on the tag. Nobody tags by
   hand. It starts one run per tag; after a failed or rejected release, re-run that run.
3. `release.yml` runs the checks, verifies the package, waits for the `release` environment approval, takes a
   short-lived token from `rust-lang/crates-io-auth-action` and publishes `ntfskit`.
4. The publish step asks the crates.io sparse index (`.github/scripts/crate-published.sh CRATE VERSION`, no credentials)
   whether that exact version exists and skips itself if so. If the index cannot be read it fails rather than guessing.

A published version cannot be deleted from crates.io, only yanked, so the approval and the package list are the safety.

## Pinned actions

Both workflows pin every action to a commit; the comment beside each names the tag or branch.

| Action | Tag or branch | Commit | Used in |
|---|---|---|---|
| `actions/checkout` | v6 | `d23441a48e516b6c34aea4fa41551a30e30af803` | `release.yml`, the `ci` `release` job |
| `actions/checkout` | v4 (v4.4.0) | `11d5960a326750d5838078e36cf38b85af677262` | the other `ci` jobs |
| `dtolnay/rust-toolchain` | `stable` | `39008827e6b4319a349e9a42dfc90579dd25f1ca` | `release.yml`, `ci` |
| `dtolnay/rust-toolchain` | `1.85` (installs 1.85.1) | `fe2a6b492f0a6e876680b967f83ad7deee724673` | the `ci` `msrv` job |
| `rust-lang/crates-io-auth-action` | v1.0.6 | `3268eb413133e2960fa4ae0e963ca76380c54cd9` | `release.yml` |

The `release.yml` pins were copied from rdpkit's `release.yml` (which looked them up on 2026-12-05); the `ci.yml` pins of
`checkout` v4 and `rust-toolchain` 1.85 were looked up with `gh api` on 2027-01-01, when `checkout` v6 and v1.0.6 of the
auth action still pointed at the commits above. `dtolnay/rust-toolchain` picks the toolchain from the commit used, so its
`stable` and `1.85` commits are not interchangeable. The `ci` `features` job builds and tests with `cli` and `image` on
Linux; the `windows` job does so with `image` on Windows, where `tests/real_*.rs` and the Windows code compile.

## The MSRV job

`rust-toolchain.toml` pins `stable`, which overrides the toolchain that the `1.85` pin of `dtolnay/rust-toolchain`
installs as the default. The `msrv` job therefore names the toolchain explicitly (`cargo +1.85 ...`), with and without `--features image`. Published `vhdkit` 0.1.0 and `diskkit` 0.2.0 declare
`rust-version` 1.85, and the job passes on GitHub runners (the `ci` run of 2026-12-29).
