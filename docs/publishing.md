# Publishing to crates.io

Nothing here has been run. The crate is not published, `publish = false` is still set in `Cargo.toml`, and the name and
the decision to publish are the owner's. This page prepares the setup so that a release is a tag push. Adapted from the
rdpkit page of the same name.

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
| `ntfskit` | repository root | **Yes**, the only crate `release.yml` publishes. No dependencies at all, so there is nothing to convert. |
| `ntfskit-allocprobe` | `ntfskit-allocprobe/` | **Never.** It contains the one `unsafe` (a counting global allocator) and stays `publish = false` permanently. |
| `ntfskit-realimage` | `ntfskit-realimage/` | **Never.** An env-gated test harness with sibling path dependencies (`../../vhdkit`, `../../diskkit`). |
| `ntfskit-cli` | `ntfskit-cli/` (when merged) | **Later, owner's decision.** See "The CLI". |

Each of the three extra crates is its own workspace root (an empty `[workspace]` table), so the root crate's gates never
build them and `cargo publish -p ntfskit` cannot pick them up. The root `Cargo.toml` uses an `include` allow-list, so
none of their files (nor `.claude/` nor `.github/`) ship inside the `ntfskit` package.

## Prerequisites (from the crates.io page)

- The crate must **already be published**. The first publish needs an API token, made by the owner, used once from a
  terminal with `cargo login`, never stored in a repository or given to an agent. Trusted Publishing is for every later
  release.
- You must be an owner of the crate on crates.io, and the repository must be on GitHub (it is:
  `b1tninja-labs/ntfskit`).

## One-time setup, in order (the owner does these)

1. Check the name is still free: a public lookup, `https://crates.io/api/v1/crates/ntfskit` answers 404 when free
   (`diskkit/PLAN.md` recorded it free on 2026-12-04; names are first come).
2. Make `Cargo.toml` publishable. Already set: `description`, `license` (Apache-2.0), `repository`, `readme`, `keywords`
   (five), `categories`, `version`, `rust-version` (1.85), `exclude`. **Remove `publish = false` only when the owner says
   to publish.** Path dependencies: the root crate has none (its dev-dependencies are none either); the extra crates
   are not published.
3. Re-run the package check (below) and read the list.
4. The owner publishes 0.1.0 once with an API token (`cargo login`, then `cargo publish -p ntfskit`).
5. On crates.io: the crate's Settings, Trusted Publishing, Add, GitHub: repository owner `b1tninja-labs`, repository
   `ntfskit`, workflow filename `release.yml`, environment `release`.
6. On GitHub: Settings, Environments, New environment `release`, with required reviewers and a deployment branch or tag
   rule. This is the human gate before any release.
7. Revoke the first API token on crates.io once Trusted Publishing works.

## Path dependencies (done 2026-12-05)

- `ntfskit` (root): no dependencies at all.
- `ntfskit-cli`: `ntfskit = { path = "..", version = "0.1.0" }`, and the optional `image` feature's
  `vhdkit = { path = "../../vhdkit", version = "0.1.0", optional = true }` and `diskkit = { path = "../../diskkit",
  version = "0.1.0", optional = true }`. Cargo drops `path` on publish and uses `version`.
- `ntfskit-allocprobe` and `ntfskit-realimage` are never published; their path dependencies stay.

Publish order: `ntfskit`, then (after the index shows it) `ntfskit-cli`. The CLI also needs `vhdkit` and `diskkit` on
crates.io, because crates.io requires **every** dependency of a published crate, optional ones included, to be on the
registry. Either publish those two first or drop the `image` feature from the CLI before publishing it.

## `cargo package` results (2026-12-05)

- `ntfskit`: `cargo package -p ntfskit --allow-dirty` packaged 54 files (530 KiB, 142 KiB compressed) and **verified**
  (it compiled the extracted crate). `Cargo.toml` carries an `include` allow-list, so a new file never ships by accident.
  Shipped: `src/**`, `tests/**`, `examples/**`, `README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `LICENSE`, `PLAN.md`,
  `ROADMAP.md`, `docs/layout.md`, `docs/msrv.md`, `docs/sources.md`, `docs/publishing.md` and the tool configuration, plus
  `Cargo.toml`, `Cargo.lock` and cargo's own metadata. Not shipped: `AGENTS.md`, `.github/`, `.claude/`, `target/`, and the
  three extra crates. No disk image, capture, file extracted from the Windows image, credential or anything from
  `D:\hyperv` is in the repository or in the list (the tests build their images in code; the real-volume harness reads a
  file named by an environment variable that is not stored anywhere).
- `ntfskit-cli`: `cargo package --list` is clean (`Cargo.toml`, `Cargo.lock`, `LICENSE`, `README.md`, `src/*.rs`,
  `tests/*.rs`, `tests/support/mod.rs`, tool configuration). `cargo package` itself **cannot verify yet**: it resolves
  `ntfskit` (and the optional `vhdkit`, `diskkit`) from the crates.io index, and none is published. A default build of the
  CLI in a clone without the sibling checkouts fails for the same reason; CI therefore does not build the CLI yet.

`cargo publish --dry-run` was not run: it refuses a crate with `publish = false`, and a real publish is the owner's act.

Two items for the owner to look at before the first publish:

- **A 59-byte test vector from the [MS-XCA] section 3.3 example** is in `tests/lznt1.rs`, with its expansion. It is the
  one piece of specification-derived data; no specification prose ships (`docs/sources.md` states facts and cites
  sections). If that is not acceptable, replace it with a hand-built vector (the test would lose its normative anchor).
- `docs/sources.md` and `ROADMAP.md` describe facts from two GFDL documents (libfsntfs, Linux-NTFS). Facts (offsets,
  sizes) are used and prose is not copied; the owner should be comfortable with that statement before publishing.

## A release

Bump `version` in `Cargo.toml`, commit, tag `v<version>` and push the tag (the user does this, never an agent).
`.github/workflows/release.yml` checks that the tag matches the version, runs the same checks as `ci`, lists the package,
waits for the `release` environment approval, takes a short-lived token from `rust-lang/crates-io-auth-action` and runs
`cargo publish -p ntfskit`. A published version cannot be deleted from crates.io, only yanked, so the approval and the
package list are the safety. While `publish = false` is set, the last step fails, which is intended.

## Pinned actions

The workflow pins each action to a commit, copied from rdpkit's `release.yml` (which looked them up on 2026-12-05):
`actions/checkout` v6, `dtolnay/rust-toolchain` (stable) and `rust-lang/crates-io-auth-action` v1.0.6. Not
re-verified here. `ci.yml` still uses floating tags; pin them the same way when `ci` is next edited.

## ntfskit-cli

A separate crate (own workspace, binary `ntfskit`), published second with `cargo publish --manifest-path
ntfskit-cli/Cargo.toml` (as in `release.yml`; `-p` does not apply across workspaces). Blocked until: (1) `ntfskit` 0.1.0 is
on crates.io; (2) `vhdkit` and `diskkit` are on crates.io, or the `image` feature and its two optional dependencies are
removed from `ntfskit-cli/Cargo.toml`; (3) the owner registers the CLI as its own crate on crates.io (first publish with an
API token, then its own Trusted Publisher entry for repository `ntfskit`, workflow `release.yml`, environment `release`).
