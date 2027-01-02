# Changelog

## Unreleased

- `ntfskit` program: streams whose names are not valid UTF-16 are reported by `stat` and copied by `extract --streams`
  (an unpaired surrogate shows as U+FFFD); on Windows `cat --stream` accepts them too.
- `--vhdx` reads the GPT, its backup and the protective MBR with the logical sector size the VHDX states, so a
  4,096-byte-block disk is handled (derived images only; NTFS volumes with 4,096-byte sectors remain untested).
- The `image` feature now uses `diskkit` 0.2.0; what the tool accepts is unchanged.
- Tests for a `ByteSource` that returns errors or is shorter than it says (`tests/source_faults.rs`); no library change.

## 0.2.0 (2026-12-28)

- The command-line tool is part of this crate, behind the `cli` feature (`cargo install ntfskit --features cli`), with
  VHDX support behind `image`. The separate `ntfskit-cli` crate ends at 0.1.2. The library is unchanged and still has no
  dependencies by default.
- The real-volume harness is now `tests/real_*.rs` behind `image`.

## 0.1.2 (2026-12-25)

- A version bump pushed to `main` is tagged and released by the workflows.
- `ntfskit-cli`: `extract` now exits 2 when it skips a stale file reference, a record not in use or a stream name that is
  not UTF-16 (reparse points and directory loops still exit 0). `stat` lists a DOS name unless a non-DOS name has the
  same parent.
- `ntfskit-cli` `extract`: without `--force` a file is published with a hard link, so one that appears during the copy
  is not replaced (a check before the rename where hard links are unsupported); a temporary name that is taken is
  skipped and `sanitize` reserves the `.ntfskit-tmp-` prefix; `--streams` keeps a shared parent path per directory
  instead of one copy per entry and stops past 100,000 entries in a directory (exit 2); a reparse point named as the path
  is skipped and reported (exit 0) like the children; U+2028, U+2029, the zero-width characters (U+200B to U+200D,
  U+2060 to U+2064, U+FEFF), U+00AD and the tag characters are escaped in output and replaced in file names; the
  `$ATTRIBUTE_LIST` of a hard-linked file is read once.

## 0.1.1 (2026-12-14)

Published to crates.io from tag `v0.1.1` by `release.yml`.

- `Volume::stream_of_units` opens a stream by its name as UTF-16 code units, so a stored name with an unpaired surrogate
  can be read. `Volume::stream_of` delegates to it.
- `path::resolve` now refuses a reparse point whose `$REPARSE_POINT` attribute lives in an extension record: it reads the
  component's `$ATTRIBUTE_LIST` (entry types only). A component with a malformed or oversize list is now an error from
  `resolve`.
- `ntfskit-cli` (fixes to what 0.1.0 shipped, from a security review): 8.3 short-name aliases no longer let one extracted
  file replace or merge with another; DOS-only names are listed and extracted; control and bidi characters in volume
  names are escaped in output and replaced in file names; name de-duplication is no longer quadratic; the skip list is
  bounded; one bad file no longer aborts `extract` (it exits 2 at the end); the backup GPT is used only behind a
  protective MBR.

## 0.1.0 (2026-12-05)

Initial MVP release, published to crates.io.

- Read-only, sans-I/O, `no_std` + `alloc` NTFS volume reader: boot sector, MFT records and update sequence fix-ups,
  attributes (resident and non-resident, `$STANDARD_INFORMATION`, `$FILE_NAME`, `$ATTRIBUTE_LIST`), data runs, sparse
  and LZNT1-compressed streams, directory indexes (`$I30`), `$UpCase` case folding, path resolution, `$MFTMirr`
  comparison and the volume dirty flag.
- **No normative NTFS on-disk specification exists.** Layouts come from secondary documents (libfsntfs, Linux-NTFS);
  `docs/sources.md` records every source and `ROADMAP.md` marks each row `[secondary]`. LZNT1 is the one normative
  part ([MS-XCA] 2.5).
- Checked against one real Windows Server 2025 volume (512-byte sectors): the SYSTEM hive's `regf` signature is
  reached through VHDX, GPT and NTFS; all directories list in `$UpCase` order; a sample of 29,755 files reads cleanly
  (`ntfskit-realimage/`, env-gated, outside the gates).
- Not covered: 4Kn sectors, small index records on large clusters, encrypted files (EFS), WOF, reparse-point
  following, `$LogFile` replay, writing of any kind.
- The API is not stable.
- `ntfskit-cli` 0.1.0, a separate crate published the same day: binary `ntfskit` with `info`, `ls`, `stat`, `cat` and
  `extract` on one NTFS volume image, `--json`, and a non-default `image` feature (`--vhdx`, `--partition`).
