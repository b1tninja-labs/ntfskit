# ntfskit-cli

A command-line front end of [`ntfskit`](https://crates.io/crates/ntfskit) that reads **one NTFS volume** from an image file, read-only:

    ntfskit info    <image> [--offset BYTES] [--length BYTES] [--json]
    ntfskit ls      <image> <path> [--offset BYTES] [--json]
    ntfskit stat    <image> <path> [--offset BYTES] [--json]
    ntfskit cat     <image> <path> [--stream NAME] [--offset BYTES] [--max BYTES]
    ntfskit extract <image> <path> <outdir> [--offset BYTES] [--max BYTES]
                    [--max-total BYTES] [--max-files N] [--force] [--streams] [--json]
    ntfskit --help | -h
    ntfskit --version

Install it from [crates.io](https://crates.io/crates/ntfskit-cli) (the installed binary is `ntfskit`):

    cargo install ntfskit-cli
    cargo install ntfskit-cli --features image    # adds --vhdx and --partition

It is a separate crate with its own `[workspace]`, so the root `ntfskit` crate stays I/O-free and its gates never build
it. Package `ntfskit-cli`, binary `ntfskit`, `unsafe_code = "forbid"`. Its only dependency in a default build is
`ntfskit`; argument parsing, JSON output and the FILETIME conversion are written by hand. Like the library, its
command line and output are not promised stable.

In the repository `ntfskit` is a path dependency (`..`); `vhdkit` and `diskkit` (feature `image`) come from crates.io,
so a clone of this repository alone builds, with or without the feature. Build and test it from this directory:

    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps

Add `--features image` to the last three to cover the VHDX path.

### Developing against local `vhdkit` and `diskkit` checkouts

To try unreleased changes of either, check them out beside this repository and patch the registry. Either pass the
patch on the command line, run from this directory:

    cargo test --features image --config "patch.crates-io.vhdkit.path='../../vhdkit'" --config "patch.crates-io.diskkit.path='../../diskkit'"

or add this to the end of `Cargo.toml` for the length of the work:

    [patch.crates-io]
    vhdkit = { path = "../../vhdkit" }
    diskkit = { path = "../../diskkit" }

Do not commit it, nor the `Cargo.lock` change it causes (the two entries lose their registry source and checksum). A
checkout whose version does not satisfy the requirement in `Cargo.toml` is not used; cargo warns that the patch was
unused.

## Commands

- `info`: boot geometry, MFT size, NTFS version, volume flags (dirty), and the state of the `$MFTMirr` comparison.
- `ls`: one line per entry, `record  d|f  size  name`. The DOS (8.3) twin of a long name is not listed. The size comes
  from the entry's own record, not from the possibly stale copy in the index.
- `stat`: record number, sequence, directory or file, in-use flag, hard link count, the unnamed stream's size and
  allocation, every `$DATA` stream (named ones too) with its size, residency and compressed, sparse and encrypted
  flags, the `$FILE_NAME` names (non-DOS), the reparse flag, and the four `$STANDARD_INFORMATION` times. Each time is
  printed as the raw FILETIME and as ISO-8601 UTC with seven fractional digits ([MS-DTYP] 2.3.3: 100 ns ticks since
  1601-01-01), or `out of range` when the year passes 9999. When the file has an
  `$ATTRIBUTE_LIST`, names, times and named streams are also read from its extension records (at most 64, list at most
  1 MiB); a record that is not in use, does not point back to this file or has a stale sequence number is refused with
  exit 2.
- `cat`: the unnamed (or `--stream NAME`) `$DATA` bytes to stdout, in 1 MiB chunks. Refuses a stream over `--max`
  (default 64 MiB) with exit 2 before writing anything.
- `extract`: copies a file or a directory tree into `<outdir>` (created if missing). `\docs` lands in `outdir/docs/`;
  the root `\` lands in `outdir/` itself. Only the unnamed data stream is
  copied unless `--streams` is given; each named stream then goes to `<name>~<stream>` (`~<stream>` for the root),
  sanitized like any name and counted against the same caps.

Paths use `\` or `/`; the root is `\`. Case folds with the volume's `$UpCase`; if it cannot be loaded the tool says so on
stderr and folds ASCII only.

`--json` (info, ls, stat, extract) prints one JSON document on one line, keys in a fixed order, strings escaped per
RFC 8259; an unpaired UTF-16 surrogate in a name prints as U+FFFD. Errors are never JSON: they are one line on stderr.

### Locating the volume

`--offset BYTES` is where the NTFS volume starts inside the image file (default 0). **ntfskit-cli does not read
partition tables** in the default build: partition layouts are not sourced in this repository. For a whole-disk image
find the partition start with a partition tool and pass it as `--offset`. `--length BYTES` (info only) limits the
window; by default the window runs to the end of the file.

### `extract` and hostile input

NTFS names can hold characters, device names and shapes a host file system must not receive. Every name is sanitized
before it is joined to its directory: control characters and `<>:"/\|?*` become `_`, a trailing dot or space becomes
`_` (so `.` and `..` cannot occur), a Windows device name (`CON`, `NUL`, `COM1`, ...) gets a leading `_`, an empty name
becomes `_`, a name over 200 bytes is cut, and names that collide after sanitizing (case-insensitively) get `~1`, `~2`.
The join is then checked to be exactly one plain component directly below its directory. Reparse points are never
followed (they are skipped and reported), a directory that lists itself or an ancestor is skipped, stale references and
records not in use are skipped. Limits, all refused with exit 2 and a one-line message:

| limit | default | flag |
| --- | --- | --- |
| bytes in one file | 64 MiB | `--max` |
| bytes in all | 1 GiB | `--max-total` |
| files and directories created | 100,000 | `--max-files` |
| directory nesting | 64 | fixed |
| directory entries looked at | 1,000,000 | fixed |

Each file is written under a temporary name (`.ntfskit-tmp-...`) in its destination directory and renamed when
complete; a failure removes the temporary file, so no partial file is left. Files finished before a later refusal stay.
An existing file is never overwritten without `--force`. The volume is only ever read.

## Exit codes

| code | meaning |
| --- | --- |
| 0 | ok |
| 1 | usage error (bad or missing argument, unknown option) |
| 2 | the volume, the path or a cap is bad (an `ntfskit::Error`, a missing path, a refusal over a limit) |
| 3 | I/O error (the image cannot be opened or read, stdout or the output directory cannot be written) |

## Feature `image` (not default)

    cargo build --features image
    ntfskit ls --vhdx disk.vhdx --partition 3 "\Windows"
    ntfskit info --vhdx disk.vhdx                       # --partition largest is the default

Reads the volume from a GPT partition of a VHDX through [`vhdkit`](https://crates.io/crates/vhdkit) and
[`diskkit`](https://crates.io/crates/diskkit) (optional dependencies, from crates.io). The chain follows
`ntfskit-realimage/tests/real_volume.rs`: GPT header at LBA 1 with 512-byte logical blocks (4Kn disks are not handled),
the backup GPT in the last block if the primary does not parse or verify (one warning line on stderr),
`--partition N` is the Nth *used* GPT entry counted from 1, `--partition largest` the largest. `--offset` and `--length`
do not combine with `--vhdx`. Cargo lists the two optional dependencies in `Cargo.lock` even when the feature is off.
Without the feature, `--vhdx` and `--partition` are usage errors, and the default build links only `ntfskit`.

## Status

What exists: all five commands, `--json`, the caps, the sanitizer, the `image` feature. Tests run the built binary on
small volume images built by hand in `tests/support` (derived from the layouts the root crate documents), including
hostile names, a directory loop, reparse points, a 1 TiB sparse file, a run list leaving the volume, a compressed
stream that fails on its first read, and a 70-deep directory chain; unit tests cover the sanitizer, the JSON escaping
and the FILETIME conversion.

Honest limits:

- It reads one NTFS volume image, read-only. The layouts come from secondary documents (the root crate's
  `docs/sources.md`); one real volume (512-byte sectors) has agreed with them. Everything the tests show is that the CLI
  follows the library on derived images, not that Windows agrees.
- No partition-table parsing without the `image` feature. 4Kn sectors are untested.
- `--vhdx` / `--partition` are tested on a small derived VHDX holding a GPT disk, not on a Windows-written one. The GPT
  header and entry-array CRCs are checked; a damaged primary GPT is read from the backup (with a warning), and exit 2
  means neither copy passed. The backup is looked for only in the disk's last block.
- A stream whose name is not valid UTF-16 cannot be opened (`stat` shows it as unreadable, `extract --streams` skips it).
  `extract` copies no timestamps, no ACLs, no extended attributes. EFS-encrypted and WOF-compressed files are refused,
  as in the library. A reparse point is detected from the name flag and the base record only.
- An I/O failure in the middle of a read (exit 3 from the volume source) is mapped in code but not exercised by a test.
- The overwrite check and the final rename are not one atomic step: a file created by someone else in between is
  replaced on Unix and makes the rename fail on Windows.

What is left: whatever the owner asks for. Never planned: write, repair, format or mount commands. Read-only is a design rule.
