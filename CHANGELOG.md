# Changelog

## 0.1.0 (unreleased)

Initial MVP candidate. Not published (`publish = false`).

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
