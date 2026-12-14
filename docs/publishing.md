# Publishing to crates.io

`ntfskit` 0.1.0 and `ntfskit-cli` 0.1.0 were published on 2026-12-05 (checked against the crates.io API on 2026-12-13).
This page records that first publish and describes the next release. Adapted from the rdpkit page of the same name.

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
| `ntfskit` | repository root | **Yes**, published. No dependencies at all. |
| `ntfskit-cli` | `ntfskit-cli/` | **Yes**, published. Depends on `ntfskit`, and optionally (`image`) on `vhdkit` and `diskkit`. |
| `ntfskit-allocprobe` | `ntfskit-allocprobe/` | **Never.** It contains the one `unsafe` (a counting global allocator) and stays `publish = false` permanently. |
| `ntfskit-realimage` | `ntfskit-realimage/` | **Never.** An env-gated test harness with sibling path dependencies (`../../vhdkit`, `../../diskkit`). |

Each of the three extra crates is its own workspace root (an empty `[workspace]` table), so the root crate's gates never
build them and `cargo publish -p ntfskit` cannot pick them up. The root `Cargo.toml` uses an `include` allow-list, so
none of their files (nor `.claude/` nor `.github/`) ship inside the `ntfskit` package.

## The first publish (done 2026-12-05)

- `publish = false` was removed from the library, then from the CLI, on the owner's instruction.
- crates.io shows `vhdkit` 0.1.0, `ntfskit` 0.1.0 and `diskkit` 0.1.0 published that day, and `ntfskit-cli` 0.1.0 after
  them. So the CLI kept its `image` feature.
- Neither `ntfskit` nor `ntfskit-cli` carries Trusted Publishing data for 0.1.0, as expected of a first publish, which
  needs an API token. No `v0.1.0` tag was pushed. **Do not push one now**: `release.yml` would try to publish a version
  that already exists.
- The published 0.1.0 packages carry the README and documents as they were then, which still say "not published". A
  published version cannot be changed; the next release replaces them.

Path dependencies, as published:

- `ntfskit` (root): no dependencies at all.
- `ntfskit-cli`: `ntfskit = { path = "..", version = "0.1.0" }`, and the optional `image` feature's
  `vhdkit = { path = "../../vhdkit", version = "0.1.0", optional = true }` and `diskkit = { path = "../../diskkit",
  version = "0.1.0", optional = true }`. Cargo drops `path` on publish and uses `version`.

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

- GitHub environment `release` in `b1tninja-labs/ntfskit`: exists (seen 2026-12-13), with a required reviewer and a
  deployment policy allowing `v*` tags.
- crates.io Trusted Publisher entries: **unverified**; nothing in the repository or the public API shows whether they
  exist. Each crate needs its own (`ntfskit` and `ntfskit-cli`): the crate's Settings, Trusted Publishing, Add, GitHub:
  repository owner `b1tninja-labs`, repository `ntfskit`, workflow filename `release.yml`, environment `release`. The
  owner checks or adds them.
- Once Trusted Publishing works, the owner revokes the API token used for the first publish.

## The next release

**Fix this first.** `release.yml` runs `cargo package --manifest-path ntfskit-cli/Cargo.toml --list` in its `verify`
job and `cargo publish --manifest-path ntfskit-cli/Cargo.toml` in `publish`. The workflow checks out this repository
only, and cargo cannot load the CLI's manifest without `../../vhdkit` and `../../diskkit`, even for optional
dependencies (reproduced locally on 2026-12-13 in a copy without them). As written, `verify` fails and nothing is
published. Either the workflow checks out the two sibling repositories where the paths expect them, or the CLI's
manifest stops using paths for them.

Then:

1. Bump `version` in `Cargo.toml` and in `ntfskit-cli/Cargo.toml`. The workflow publishes both, and publishing an
   already published CLI version fails. If the library's new version is outside `^0.1.0`, also update the CLI's
   `ntfskit` requirement. Update `CHANGELOG.md` and the lock files.
2. Commit, tag `v<version>` (the workflow compares it with the root `Cargo.toml` only) and push the tag. The owner does
   this, never an agent.
3. `release.yml` runs the same checks as `ci`, packages the library and lists the CLI's files, waits for the `release`
   environment approval, takes a short-lived token from `rust-lang/crates-io-auth-action`, runs
   `cargo publish -p ntfskit`, waits, and publishes the CLI.

A published version cannot be deleted from crates.io, only yanked, so the approval and the package list are the safety.
Some comments and step names in `release.yml` still describe the state before the first publish.

## Pinned actions

The workflow pins each action to a commit, copied from rdpkit's `release.yml` (which looked them up on 2026-12-05):
`actions/checkout` v6, `dtolnay/rust-toolchain` (stable) and `rust-lang/crates-io-auth-action` v1.0.6. Not
re-verified here. `ci.yml` still uses floating tags; pin them the same way when `ci` is next edited. `ci.yml` does not
build the CLI.
