# The `ntfskit` command-line tool

The `ntfskit` program reads **one NTFS volume** from an image file, read-only:

    ntfskit info    <image> [--offset BYTES] [--length BYTES] [--json]
    ntfskit ls      <image> <path> [--offset BYTES] [--json]
    ntfskit stat    <image> <path> [--offset BYTES] [--json]
    ntfskit cat     <image> <path> [--stream NAME] [--offset BYTES] [--max BYTES]
    ntfskit extract <image> <path> <outdir> [--offset BYTES] [--max BYTES]
                    [--max-total BYTES] [--max-files N] [--force] [--streams] [--json]
    ntfskit --help | -h
    ntfskit --version

Install it from [crates.io](https://crates.io/crates/ntfskit); the program is behind the `cli` feature:

    cargo install ntfskit --features cli
    cargo install ntfskit --features image    # also --vhdx and --partition

It lives in `src/bin/ntfskit/`. `unsafe_code = "forbid"` covers it, and with `cli` alone it has no dependencies:
argument parsing, JSON output and the FILETIME conversion are written by hand. Its command line and output are not
promised stable. Up to 0.1.2 it was a separate crate, `ntfskit-cli`, which gets no further releases.

    cargo test --features cli      # the program's tests
    cargo test --features image    # and the VHDX path

## Commands

- `info`: boot geometry, MFT size, NTFS version, volume flags (dirty), and the state of the `$MFTMirr` comparison.
- `ls`: one line per entry, `record  d|f  size  name`. The DOS (8.3) twin of a long name is not listed (`extract` does
  not copy it either); a DOS-namespace entry with no long name for the same file in that directory is listed and copied.
  The size comes from the entry's own record, not from the possibly stale copy in the index.
- `stat`: record number, sequence, directory or file, in-use flag, hard link count, the unnamed stream's size and
  allocation, every `$DATA` stream (named ones too) with its size, residency and compressed, sparse and encrypted
  flags, the `$FILE_NAME` names (a DOS name is left out only when a non-DOS name has the same parent), the reparse
  flag, and the four `$STANDARD_INFORMATION` times. Each time is printed as the raw FILETIME and as ISO-8601 UTC with seven fractional digits ([MS-DTYP] 2.3.3: 100 ns ticks since
  1601-01-01), or `out of range` when the year passes 9999. When the file has an
  `$ATTRIBUTE_LIST`, names, times and named streams are also read from its extension records (at most 64, list at most
  1 MiB); a record that is not in use, does not point back to this file or has a stale sequence number is refused with
  exit 2.
- `cat`: the unnamed (or `--stream NAME`) `$DATA` bytes to stdout, in 1 MiB chunks. Refuses a stream over `--max`
  (default 64 MiB) with exit 2 before writing anything. `NAME` is matched unit for unit, case-sensitively. On Windows it
  may hold an unpaired surrogate (the command line is UTF-16), given as a separate argument, not as `--stream=NAME`; on
  other hosts it must be UTF-8, and `extract --streams` is how such a stream is read. No output prints the surrogate's
  code unit (see below), so the caller has to know it.
- `extract`: copies a file or a directory tree into `<outdir>` (created if missing). `\docs` lands in `outdir/docs/`;
  the root `\` lands in `outdir/` itself. Only the unnamed data stream is
  copied unless `--streams` is given; each named stream then goes to `<name>~<stream>` (`~<stream>` for the root),
  sanitized like any name and counted against the same caps. A stream whose name is not valid UTF-16 is copied too:
  in the file name each unpaired surrogate is U+FFFD, and names that then print alike get `~1`, `~2` in the order the
  streams are stored.

Paths use `\` or `/`; the root is `\`. Case folds with the volume's `$UpCase`; if it cannot be loaded the tool says so on
stderr and folds ASCII only.

`--json` (info, ls, stat, extract) prints one JSON document on one line, keys in a fixed order, strings escaped per
RFC 8259; an unpaired UTF-16 surrogate in a name prints as U+FFFD, as it does in text output, so two stream names that
differ only there are listed alike. Errors are never JSON: they are one line on stderr.

Names come from the image, so they are never written raw: in text output and on stderr, control characters (C0, DEL,
C1), bidirectional controls (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069) and invisible characters
(U+00AD, U+200B to U+200D, U+2028, U+2029, U+2060 to U+2064, U+FEFF, U+E0000 to U+E007F) are shown as `\u{...}`; in
JSON they are `\u....` escapes. U+200D is among them, so an emoji joined with it shows as its parts with `\u{200d}`
between them (and becomes `_` in a file name) rather than as one glyph. `cat` writes the file's bytes as they are.

### Locating the volume

`--offset BYTES` is where the NTFS volume starts inside the image file (default 0). **The program does not read
partition tables** in the default build: partition layouts are not sourced in this repository. For a whole-disk image
find the partition start with a partition tool and pass it as `--offset`. `--length BYTES` (info only) limits the
window; by default the window runs to the end of the file.

### `extract` and hostile input

NTFS names can hold characters, device names and shapes a host file system must not receive. Every name is sanitized
before it is joined to its directory: control characters, bidirectional controls, the invisible characters above and
`<>:"/\|?*` become `_`, a name starting with `.ntfskit-tmp-` (any case, reserved for temporary files) gets a leading `_`, a
trailing dot or space becomes `_` (so `.` and `..` cannot occur), a Windows device name (`CON`, `NUL`, `COM1`, `COM¹`,
`CONIN$`, ...) gets a leading `_`, an empty name becomes `_`, a name over 200 bytes is cut, and names that collide after
sanitizing (case-insensitively) get `~1`, `~2`. The join is then checked to be exactly one plain component directly below
its directory.

A host with 8.3 names also answers to a short alias: after `longfilename.txt` is written, `LONGFI~1.TXT` names the same
file. When something already answers to a name, `extract` asks the host what it is really called; if that differs by
more than case, the name counts as taken and the entry gets `~N`, with `--force` too, for files, directories and streams.

Reparse points are never followed, whether the `$REPARSE_POINT` is in the file's record or only named by its
`$ATTRIBUTE_LIST`. They (also when one is the path named on the command line) and a directory that lists itself or an
ancestor are skipped and reported; these alone leave the exit code 0.

A **bad entry** does not stop the run: an unreadable record, a torn or corrupt file or directory, an encrypted or
unsupported stream, a file over `--max`, a directory nested too deep, a stale file reference, a record not in use. It
is reported as skipped, the rest is extracted,
and the exit code is 2. If the path named on the command line is itself the bad file, that is the one-line error. The
report keeps the first 10,000 skips (paths cut to 1,024 bytes) and counts the rest: a last line on stderr, or
`skipped_omitted` in JSON.

Limits (the three that bound the whole run stop it at once, with exit 2 and a one-line message, as does a failure to
write the output, and so does an existing file without `--force`):

| limit | default | flag |
| --- | --- | --- |
| bytes in one file | 64 MiB | `--max` |
| bytes written in all, those of removed partial files too | 1 GiB | `--max-total` |
| files and directories created | 100,000 | `--max-files` |
| directory nesting | 64 | fixed |
| directory entries looked at, DOS twins included | 1,000,000 | fixed |
| entries of one directory with `--streams` | 100,000 | fixed (over it: exit 2; extract a subdirectory) |

Each file is written under a temporary name (`.ntfskit-tmp-<pid>-<n>`) in its destination directory and published when
complete; a failure removes the temporary file, so no partial file is left (a hard kill or power loss can leave one; it
is safe to delete, and a later run skips a temporary name that is taken). Files finished before a later refusal stay.
Without `--force` the file is published with a hard link, which fails if the target exists, so a file that appears during
the copy is never replaced. With `--force` it is replaced by the rename alone: if that fails the old file is still
there (on Windows a read-only file is such a case: exit 3). The volume is only ever read.

## Exit codes

| code | meaning |
| --- | --- |
| 0 | ok |
| 1 | usage error (bad or missing argument, unknown option) |
| 2 | the volume, the path or a cap is bad (an `ntfskit::Error`, a missing path, a refusal over a limit), or `extract` could not copy some entries |
| 3 | I/O error (the image cannot be opened or read, stdout or the output directory cannot be written) |

## Feature `image` (not default)

    cargo build --features image
    ntfskit ls --vhdx disk.vhdx --partition 3 "\Windows"
    ntfskit info --vhdx disk.vhdx                       # --partition largest is the default

Reads the volume from a GPT partition of a VHDX through [`vhdkit`](https://crates.io/crates/vhdkit) and
[`diskkit`](https://crates.io/crates/diskkit) (optional dependencies, from crates.io). The chain follows
`tests/real_volume.rs`: GPT header at LBA 1, with the logical block size the VHDX states (512 or 4,096 bytes;
no other size is tried, and every LBA, the protective MBR's included, counts those blocks),
the backup GPT in the last block if the primary does not parse or verify (one warning line on stderr) and LBA 0 holds a
protective MBR,
`--partition N` is the Nth *used* GPT entry counted from 1, `--partition largest` the largest. A used entry whose range
is bad is skipped with a warning (it keeps its number), and is an error only when it is the one asked for. `--offset` and
`--length` do not combine with `--vhdx`.

The protective MBR is required because a disk reformatted with a legacy MBR can keep a stale backup GPT: `diskkit`'s
`docs/sources.md` records this from UEFI 2.10, 5.3.2 ("check LBA 0 for a protective MBR"). The check is `diskkit`'s MBR
parser: the signature, records inside the disk and not overlapping, and one of type 0xEE. If LBA 0 cannot be read or
fails that, the backup is not used. Cargo lists the two optional dependencies in `Cargo.lock` even when the feature is off.
Without the feature, `--vhdx` and `--partition` are usage errors, and a build without it has no dependencies.

## Status

What exists: all five commands, `--json`, the caps, the sanitizer, the `image` feature. Tests run the built binary on
small volume images built by hand in `tests/cli_support` (derived from the layouts the crate documents), including
hostile names, a directory loop, reparse points, a 1 TiB sparse file, a run list leaving the volume, a compressed
stream that fails on its first read, and a 70-deep directory chain; unit tests cover the sanitizer, the JSON escaping
and the FILETIME conversion.

Honest limits:

- It reads one NTFS volume image, read-only. The layouts come from secondary documents (`sources.md`); one real volume (512-byte sectors) has agreed with them. Everything the tests show is that the program
  follows the library on derived images, not that Windows agrees.
- No partition-table parsing without the `image` feature. NTFS volumes with 4,096-byte sectors are untested; a 4Kn VHDX's GPT is
  tested on derived images only.
- `--vhdx` / `--partition` are tested on a small derived VHDX holding a GPT disk, not on a Windows-written one. The GPT
  header and entry-array CRCs are checked; a damaged primary GPT is read from the backup (with a warning), and exit 2
  means neither copy passed, or the backup was ruled out by LBA 0. The backup is looked for only in the disk's last
  block, and a good primary GPT is used whatever LBA 0 holds.
- `extract` copies no timestamps, no ACLs, no extended attributes. EFS-encrypted and WOF-compressed files are refused,
  as in the library.
- 8.3 aliases are recognized where the host reports a file's long name (Windows). A Linux mount of a file system with
  short names (vfat) does not, so an alias there is not recognized. The end-to-end test of the alias case runs only when
  the temporary directory is on a volume that creates 8.3 names; the decision itself is unit-tested everywhere.
- An I/O failure in the middle of a read (exit 3 from the volume source) is mapped in code but not exercised by a test.
- On an output file system without hard links, the no-overwrite publish falls back to a check right before the rename:
  a file created by someone else in that instant is replaced.

What is left: whatever the owner asks for. Never planned: write, repair, format or mount commands. Read-only is a design rule.
