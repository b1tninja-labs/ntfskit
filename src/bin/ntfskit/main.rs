//! `ntfskit info|ls|stat|cat|extract`: a read-only command-line front end of the `ntfskit` crate.
//!
//! It opens one image file read-only, reads it by position (never a shared cursor, never a write
//! to the image) and treats the bytes from `--offset` as one NTFS volume. Without the `image`
//! feature it does not parse partition tables: for a whole-disk image the caller finds the
//! partition start with a partition tool. With the feature, `--vhdx` and `--partition` read a
//! GPT partition of a VHDX through `vhdkit` and `diskkit`.
//!
//! Exit codes: 0 ok, 1 usage error, 2 the volume, the path or a cap is bad (an `ntfskit::Error`
//! or a refusal), 3 an I/O error. Diagnostics are one line on stderr.

mod args;
mod cmd;
mod extract;
mod facts;
mod filetime;
#[cfg(feature = "image")]
mod image;
mod json;
mod source;
mod text;

use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;

use ntfskit::Error;
use ntfskit::volume::Volume;

use args::{Command, Request};

const HELP: &str = "\
ntfskit: read one NTFS volume, read-only

USAGE:
    ntfskit info    <image> [--offset BYTES] [--length BYTES] [--json]
    ntfskit ls      <image> <path> [--offset BYTES] [--json]
    ntfskit stat    <image> <path> [--offset BYTES] [--json]
    ntfskit cat     <image> <path> [--stream NAME] [--offset BYTES] [--max BYTES]
    ntfskit extract <image> <path> <outdir> [--offset BYTES] [--max BYTES]
                    [--max-total BYTES] [--max-files N] [--streams] [--force] [--json]
    ntfskit --help | -h
    ntfskit --version

COMMANDS:
    info     the boot geometry, MFT size, NTFS version, dirty flag and mirror state
    ls       list a directory: record number, d (directory) or f (file), size, name
    stat     one file or directory: record, sequence, type, sizes, data streams, flags, times
    cat      write a file's data stream to stdout
    extract  copy a file, or a directory tree, into <outdir> (created if missing)

OPTIONS:
    --offset BYTES    byte offset of the NTFS volume inside the image file (default 0).
                      The image must be a volume, or you must give the start of the
                      partition: without the `image` feature ntfskit does not read
                      partition tables. For a whole-disk image find the partition start
                      with a partition tool.
    --length BYTES    (info) length of the volume in bytes (default: to the end of the file)
    --json            one JSON document on stdout instead of text
    --stream NAME     (cat) a named data stream instead of the unnamed one
    --max BYTES       (cat, extract) refuse a file larger than this (default 67108864)
    --max-total BYTES (extract) refuse to write more than this in all (default 1073741824)
    --max-files N     (extract) refuse to create more files and directories (default 100000)
    --force           (extract) overwrite existing files
    --streams         (extract) also write each named data stream, to a file <name>~<stream>
                      next to its file or directory; the caps count these files too
    --vhdx FILE       (feature `image`) read the volume from a partition of this VHDX
                      instead of <image>; --offset and --length do not apply
    --partition N     (feature `image`) the Nth used GPT entry, from 1, or `largest`
                      (the default with --vhdx)

PATHS use '\\' or '/' between components; the root is '\\'. Case is folded with the
volume's $UpCase table, or ASCII only (with a warning) if it cannot be loaded.

extract sanitizes every name it creates (separators, control characters, <>:\"|?*, reserved
device names and trailing dots or spaces become `_`), never follows a reparse point, writes
each file under a temporary name and renames it when complete, and copies only the unnamed
data stream unless --streams is given. An entry that cannot be read is skipped and reported,
the rest is extracted, and the exit code is 2.

EXAMPLES:
    ntfskit info volume.img
    ntfskit ls disk.img \"\\Windows\\System32\" --offset 1048576 --json
    ntfskit stat volume.img \"\\Windows\\System32\\config\\SYSTEM\"
    ntfskit cat volume.img \"\\Windows\\System32\\config\\SYSTEM\" > SYSTEM.hive
    ntfskit extract volume.img \"\\Windows\\System32\\config\" out --streams

    With the `image` feature, from partition 3 of a VHDX:
    ntfskit ls --vhdx disk.vhdx --partition 3 \"\\Windows\"

EXIT CODES:
    0 ok   1 usage error   2 bad volume, path or cap   3 I/O error
";

/// Why the run failed: the exit code and a one-line message.
#[derive(Debug)]
pub struct Failure {
    code: u8,
    message: String,
}

impl Failure {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
        }
    }

    fn io(message: impl Into<String>) -> Self {
        Self {
            code: 3,
            message: message.into(),
        }
    }

    fn bad(message: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: message.into(),
        }
    }
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        // A source that holds the bytes but cannot deliver them is an I/O problem.
        let code = if e == Error::Source { 3 } else { 2 };
        Self {
            code,
            message: e.to_string(),
        }
    }
}

/// Write `text` to stdout.
///
/// # Errors
///
/// An I/O failure (exit code 3).
pub fn emit(text: &str) -> Result<(), Failure> {
    std::io::stdout()
        .lock()
        .write_all(text.as_bytes())
        .map_err(|e| Failure::io(format!("cannot write to stdout: {e}")))
}

fn run(raw: &[OsString]) -> Result<(), Failure> {
    let parsed = match args::parse(raw)? {
        Request::Help => return emit(HELP),
        Request::Version => return emit(&format!("ntfskit {}\n", env!("CARGO_PKG_VERSION"))),
        Request::Run(parsed) => parsed,
    };
    let source = source::open(&parsed.selector)?;
    let start = source.start();
    let volume = Volume::open(source)?;
    match parsed.command {
        Command::Info => cmd::info(&volume, start, parsed.json),
        Command::Ls => cmd::ls(&volume, &parsed.path, parsed.json),
        Command::Stat => cmd::stat(&volume, &parsed.path, parsed.json),
        Command::Cat => cmd::cat(&volume, &parsed.path, &parsed.stream, parsed.max),
        Command::Extract => extract::extract(
            &volume,
            &parsed.path,
            &parsed.outdir,
            &extract::Limits {
                max_file: parsed.max,
                max_total: parsed.max_total,
                max_files: parsed.max_files,
                force: parsed.force,
                streams: parsed.streams,
            },
            parsed.json,
        ),
    }
}

fn main() -> ExitCode {
    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    match run(&raw) {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            eprintln!("ntfskit: {}", text::escape(&f.message));
            ExitCode::from(f.code)
        }
    }
}
