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

## Install

The library, from [crates.io](https://crates.io/crates/ntfskit) (no dependencies):

    cargo add ntfskit

The command-line tool, [`ntfskit-cli`](https://crates.io/crates/ntfskit-cli) (the binary is called `ntfskit`):

    cargo install ntfskit-cli
    cargo install ntfskit-cli --features image    # adds --vhdx and --partition, through `vhdkit` and `diskkit`

## Usage

The example below is `examples/read_file.rs`: it is compiled with the crate's examples and run against a derived image by
`tests/readme.rs`, which also checks that this README shows it verbatim. For a command-line tool (`info`, `ls`, `stat`, `cat`, `extract`, `--json`) see `ntfskit-cli/`
(published as a separate crate, so this one keeps no I/O; plan and status in `ROADMAP.md`).

```rust
//! Read one file out of a raw NTFS volume image.
//!
//!     cargo run --example read_file -- volume.img 0 '\Windows\System32\config\SYSTEM' > out.bin
//!
//! The image must be one NTFS volume (a partition, not a whole disk); the second argument is the byte offset of
//! the volume inside the file. The whole file is loaded into memory: this is an example, not a tool (see
//! `ntfskit-cli` for one).

use ntfskit::path::{UpCase, read_file};
use ntfskit::volume::Volume;

/// Open the volume at `offset` in `image_path` and return the bytes of the unnamed data stream at `path`.
///
/// # Errors
///
/// A message when the image cannot be read, is not an NTFS volume, or has no such file.
pub fn run(image_path: &str, offset: usize, path: &str) -> Result<Vec<u8>, String> {
    let image = std::fs::read(image_path).map_err(|e| e.to_string())?;
    let volume = image
        .get(offset..)
        .ok_or("offset past the end of the image")?;
    let vol = Volume::open(volume).map_err(|e| e.to_string())?;
    // Case-insensitive names need the volume's `$UpCase` table; fall back to ASCII folding without it.
    let upcase = UpCase::load(&vol).unwrap_or_else(|_| UpCase::ascii());
    read_file(&vol, &upcase, path, 64 << 20)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no such file".to_string())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, image, offset, path] = &args[..] else {
        eprintln!("usage: read_file <image> <offset> <path>");
        std::process::exit(1);
    };
    let offset = offset.parse().unwrap_or_else(|_| {
        eprintln!("offset must be a number of bytes");
        std::process::exit(1);
    });
    match run(image, offset, path) {
        Ok(bytes) => {
            use std::io::Write;
            std::io::stdout().write_all(&bytes).expect("write stdout");
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    }
}
```

For a file whose attributes spill into extension records `Volume::stream_of` (or `stream_of_units`, for a stream name given as UTF-16 code units) follows `$ATTRIBUTE_LIST`; directory
listing lives in `ntfskit::dir`; path resolution and `$UpCase` case folding in `ntfskit::path`. The API is not stable.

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
