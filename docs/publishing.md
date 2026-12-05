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
build them and `cargo publish -p ntfskit` cannot pick them up. The root `Cargo.toml` also lists them in `exclude`, so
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

## What would ship (checked 2026-12-05)

`cargo package -p ntfskit --allow-dirty` (a local package and verify build; nothing is uploaded) packaged 57 files,
527 KiB (141 KiB compressed), and built from the tarball. `cargo publish --dry-run` is **not** the check here: it refuses a
crate with `publish = false`. The list is: the license and config files (`Cargo.toml`, `Cargo.lock`, `LICENSE`,
`clippy.toml`, `rustfmt.toml`, `rust-toolchain.toml`, `.gitignore`), `README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`,
`AGENTS.md`, `PLAN.md`, `ROADMAP.md`, `docs/*.md`, `examples/read_file.rs`, all of `src/`, and all of `tests/` (the derived
image builders, `tests/crafted/`, `tests/volimg/`, the test files). Not in it, by construction: any disk image, anything
extracted from the Windows image, any capture, anything from `D:\hyperv`, `.claude/`, `.github/`, and the three extra
crates (and `target/`). The repository holds no such file at all (checked with a search of tracked files).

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

## The CLI

`ntfskit-cli` (a separate crate, binary `ntfskit`) depends on `ntfskit` by path (`..`) and, behind the non-default `image`
feature, on `vhdkit` and `diskkit` by path (`../../vhdkit`, `../../diskkit`), none of which is published. To publish it:
(1) publish `ntfskit` first; (2) change its `ntfskit` dependency to `ntfskit = { version = "0.1", path = ".." }` (cargo
uses the version when publishing); (3) drop the `image` feature, or publish `vhdkit` and `diskkit` first and give them
versions the same way, because a published crate cannot have a path-only dependency; (4) add a second step
`cargo publish -p ntfskit-cli` after the `ntfskit` step in `release.yml` and register the CLI as its own crates.io
crate with its own Trusted Publisher entry. Do not do any of this until the owner decides; nothing here changes the
path dependencies.
