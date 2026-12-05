# Crate layout

A single crate: `Cargo.toml`, `src/lib.rs`, `tests/`. `ntfskit-allocprobe/` is a separate crate (its own
workspace) that holds the one `unsafe` item, a counting allocator, for the allocation probe.

- Library code lives under `src/`; keep `lib.rs` to module declarations and re-exports.
- Integration tests live in `tests/` and use only the public API. Unit tests sit beside the code in
  `#[cfg(test)]` modules.
- Lints are configured in the manifest (`[lints]`), not with `#![...]` attributes scattered in files.
- The crate is `no_std` with `alloc`.

## Modules, by layer

Lower layers know nothing of higher ones.

### Bytes in

- `source`: the `ByteSource` trait, the only way bytes enter the crate (one source is one volume); implemented
  for `[u8]` and `&T`.
- `le`: bounds-checked little-endian reads from a slice; a short slice is `Error::Truncated`, never a panic.
- `error` (private): the one `Error` type, re-exported at the crate root.

### Structures (parsers over byte slices)

- `boot`: the boot sector: geometry, MFT location, record sizes.
- `record`: the file record header and file references.
- `fixup`: update sequence array fix-ups, applied to a copy of the record.
- `attr`: attribute headers, the walk over a record's attributes, type codes, resident and non-resident forms,
  flags.
- `attrlist`: the `$ATTRIBUTE_LIST` attribute value.
- `filename`: the `$FILE_NAME` attribute body.
- `runs`: data run decoding.
- `index`: index root, index records and index entries, on slices that are already fixed up.
- `lznt1`: the LZNT1 decompressor ([MS-XCA] 2.5; the only normatively specified piece).

### Readers (built on the structures and a source)

- `volume`: `Volume` (boot sector plus the `$MFT` stream; `read_record`, `stream`, `stream_of`) and `Stream`
  (`extents`, `read_at` through resident bytes, runs and compression units), plus `mirror_report` and `volume_info`.
- `dir`: walking and exact (case-sensitive) lookup in a directory's `$I30` index.
- `path`: `$UpCase` loading and case folding (layout inferred), lookup (ordered descent with a scan fallback) and path
  resolution from record 5 (`resolve`, `read_file`).

## Tests

- `tests/common/mod.rs`: a small NTFS-shaped volume builder (512-byte sectors, 1,024-byte clusters and records, an
  eight-record MFT). **Derived, not real**: every byte is built by hand from the layouts in `docs/sources.md`.
- Per-row test files (`boot`, `record`, `attr`, `attrlist`, `runs`, `index`, `lznt1`, `mft`, `read`, and others)
  use the public API and the builder. Rows that are not built have `#[ignore]` stubs naming the row id (`spec`,
  `consumer`, and parts of `mft`, `read`, `index`, `lznt1`); stubs are filled in, never deleted.
- `tests/crafted/mod.rs`: the table of damaged inputs. It is shared: `tests/hostile.rs` checks that each case ends in
  the expected error, and `ntfskit-allocprobe` runs the same table under a counting allocator with caps on the
  largest single allocation and the peak of live bytes.
