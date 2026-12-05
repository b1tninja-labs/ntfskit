# ntfskit

A read-only, sans-I/O, `no_std` + `alloc` NTFS volume reader in Rust: files and directories out of a volume, built so
that a registry hive can be read from a Windows image. The intended stack is
`vhdkit` (the disk image) -> `diskkit` (the partition) -> `ntfskit` (the file bytes) -> `winhive` (the hive).

The caller supplies the bytes of one volume through the `ByteSource` trait. The crate owns no file, socket, clock or
random source, and every length, count and offset read from the volume is checked against the volume and a cap before
it sizes an allocation or a loop.

## What it is not

- It never writes a volume.
- It does not replay `$LogFile`: a volume that was not cleanly unmounted is read as it is on disk.
- It does not decrypt EFS: an encrypted stream is reported and its content is refused.
- It does not read WOF-compressed files.
- It has been checked against one real volume only (see below); 4Kn sectors are untested.

## Status: read this before relying on it

**No normative specification of the NTFS on-disk format exists.** Microsoft publishes none: the Open Specifications
([MS-FSCC], [MS-FSA]) name attributes and API flag values but give no boot sector, record header, attribute type codes,
run-list encoding or index structure. Every layout in this crate therefore comes from **secondary** documents written
by observation: the libfsntfs documentation by Joachim Metz and the Linux-NTFS documentation, both published under the
GFDL. Facts (offsets, widths, codes) are used; their prose is not copied. `docs/sources.md` records which document
supports which structure and where the two disagree.

**Only one real volume has been read so far** (a Windows Server 2025 evaluation image, 512-byte sectors; see
`docs/sources.md`, "Real-volume check"): it agreed with the documents wherever it was checked, and the checks live in the
env-gated harness `ntfskit-realimage/`. The unit and integration tests run on small images built by hand from the
documents (`tests/common`), so a passing test there shows that the code follows the documents, not that Windows agrees
with them. `ROADMAP.md` is the obligation matrix: a row marked `[ok]` has tests derived from the documents that were each
shown to fail once when the behaviour was deliberately broken; a row marked `[open]` is not built or only partly built.
Still open: the remaining unverified layouts (4Kn sectors, small index records, a resident compressed flag:
`ntfs.spec.owner-image`), the conflicts between the two documents that the real volume did not settle
(`ntfs.spec.implementation-check`) and parsing the hive end to end with `winhive` (`ntfs.consumer`; the hive's `regf`
signature is reached).
Path resolution and compressed streams are built, but on the same footing: derived from the secondary documents,
unconfirmed.

The one normative part is the LZNT1 decompression algorithm, [MS-XCA] section 2.5 (`src/lznt1.rs`). How NTFS arranges
compression units around it is, again, secondary.

The API is not stable.

## Usage

```rust,ignore
use ntfskit::attr::AttrType;
use ntfskit::volume::Volume;

// `image` holds the bytes of one NTFS volume (a partition, not a whole disk).
// `[u8]` implements `ByteSource`; so can any type of yours.
let vol = Volume::open(&image[..])?;

// Record number 1 of the MFT, then its unnamed `$DATA` stream.
let record = vol.read_record(1)?;
if let Some(stream) = vol.stream(&record, AttrType::Data, "")? {
    let mut buf = vec![0u8; usize::try_from(stream.size())?.min(4096)];
    stream.read_at(vol.source(), 0, &mut buf)?;
}

// For a file whose attributes spill into extension records, use `stream_of`,
// which follows `$ATTRIBUTE_LIST`:
let stream = vol.stream_of(1, AttrType::Data, "")?;
```

Directory listing lives in `ntfskit::dir`. Path resolution and `$UpCase` case folding live in `ntfskit::path` (`resolve`, `read_file`); the `$UpCase` layout is an inference.

## Develop

All four must pass:

    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    cargo doc --no-deps

Rules:

- No dependencies. A dependency needs a stated reason.
- No `unsafe`: `Cargo.toml` sets `unsafe_code = "forbid"`.
- Minimum supported Rust version 1.85 (`docs/msrv.md`).

### The allocation probe

`ntfskit-allocprobe/` is a separate crate (its own workspace, never published, not part of the four gates above). It
holds a counting `#[global_allocator]`, which needs `unsafe`, so it is the only place `unsafe` is allowed, in one file
(`src/counting_alloc.rs`); a test checks that it stays there. It replays the crafted hostile inputs of
`tests/crafted/mod.rs` and checks that no input field sized an allocation before it was validated.

    cd ntfskit-allocprobe
    cargo test
    cargo test -- --nocapture    # also prints the largest allocation and peak per case

## More

- `ROADMAP.md`: the obligation matrix and the open decisions.
- `docs/sources.md`: what the sources are, what each layout rests on, the conflicts between them.
- `docs/layout.md`: the module map. `CONTRIBUTING.md`: how to contribute.

## Licence

Apache-2.0; see `LICENSE`. The secondary documents are GFDL, which is why their prose is not reproduced here, only
the layout facts they describe.
