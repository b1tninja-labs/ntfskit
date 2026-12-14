# Changelog

## Unreleased

- `ntfskit-cli`: `extract` now exits 2 when it skips a stale file reference, a record not in use or a stream name that is
  not UTF-16 (reparse points and directory loops still exit 0). `stat` lists a DOS name unless a non-DOS name has the
  same parent.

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
