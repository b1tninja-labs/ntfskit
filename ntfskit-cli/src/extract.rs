//! `extract`: copy a file or a directory tree out of the volume into a local directory.
//!
//! The volume is only read. Every name that reaches the host file system is sanitized (see
//! [`sanitize`]) and joined with a check that the result is one plain component below its
//! directory, so nothing can leave the output directory by construction. Reparse points are
//! never followed. With `--streams`, each named `$DATA` stream is a file `<name>~<stream>`,
//! sanitized like any name, under the same caps; the files of a directory claim their names
//! before its stream files do. Each file is written to a temporary name in its destination directory and
//! renamed when complete, so a failed copy leaves no partial file. Caps bound the depth, the
//! number of entries, the bytes of each file and the bytes in all; the data moves in 1 MiB
//! chunks.
//!
//! A bad entry (unreadable, torn, encrypted, unsupported, over the per-file cap, nested too
//! deep) is recorded as a skip and the walk goes on; the run then ends with exit code 2. The
//! caps on the whole run (bytes, files, entries visited), a failure of the output side and an
//! I/O error of the image stop at once. A stale file reference, a record not in use and a stream
//! name that is not UTF-16 are bad entries too: something listed was not copied. Policy skips
//! (reparse points, directory loops) do not change the exit code.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ntfskit::attr::AttrType;
use ntfskit::dir::Directory;
use ntfskit::path::FLAG_REPARSE;
use ntfskit::volume::Volume;
use ntfskit::{ByteSource, Error};

use crate::cmd::{CHUNK, Child, Listing, children, load_upcase, resolve_or_fail};
use crate::facts::{self, Want};
use crate::json::{self, Obj};
use crate::text::{clip, escape, is_unsafe};
use crate::{Failure, emit};

/// The deepest directory nesting extracted.
pub const MAX_DEPTH: usize = 64;
/// The most directory entries looked at, whatever becomes of them.
const MAX_VISITS: u64 = 1_000_000;
/// The longest sanitized name, in bytes (most host file systems allow 255).
const MAX_NAME_BYTES: usize = 200;
/// The most skipped entries kept for the report; the rest are only counted.
pub const MAX_SKIPPED: usize = 10_000;
/// The longest path kept in the report, in bytes as printed (escapes included).
pub const MAX_SHOWN_BYTES: usize = 1024;

/// The caps and switches of one run.
pub struct Limits {
    pub max_file: u64,
    pub max_total: u64,
    pub max_files: u64,
    pub force: bool,
    /// Also write named `$DATA` streams.
    pub streams: bool,
}

/// A file or directory whose named streams are still to be written beside it.
struct Pending {
    index: u64,
    /// The host name of the file or directory (empty for the root).
    base: String,
    shown: String,
}

/// Windows device names, refused as file names on that host and renamed everywhere.
fn reserved(stem: &str) -> bool {
    let upper = stem.trim_end_matches(' ').to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        upper.strip_prefix(p).is_some_and(|rest| {
            let mut chars = rest.chars();
            // The superscript digits are device names too.
            matches!(
                chars.next(),
                Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}')
            ) && chars.next().is_none()
        })
    })
}

/// A name safe to create on any host: control characters, bidirectional controls and `<>:"/\|?*` become `_`; a trailing
/// dot or space becomes `_` (so `.` and `..` are never produced); a Windows device name gets a
/// leading `_`; an empty name becomes `_`; a very long name is cut. Unpaired surrogates were
/// already U+FFFD when the name was decoded.
pub fn sanitize(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if is_unsafe(c) || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    while s.len() > MAX_NAME_BYTES {
        s.pop();
    }
    let kept = s.trim_end_matches(['.', ' ']).len();
    let trailing = s.len() - kept;
    s.truncate(kept);
    s.push_str(&"_".repeat(trailing));
    if reserved(s.split('.').next().unwrap_or("")) {
        s.insert(0, '_');
    }
    if s.is_empty() {
        s.push('_');
    }
    s
}

/// The names claimed in one output directory: sanitized, and distinct ignoring case.
#[derive(Default)]
struct Names {
    used: HashSet<String>,
    /// For each folded name already in use, the next `~N` to try.
    next: HashMap<String, u64>,
}

impl Names {
    /// The sanitized form of `wanted`, distinct from every name claimed before and not `taken`
    /// by something on the host.
    fn claim(&mut self, wanted: &str, taken: impl Fn(&str) -> bool) -> String {
        let base = sanitize(wanted);
        let key = base.to_lowercase();
        if self.used.insert(key.clone()) && !taken(&base) {
            return base;
        }
        let next = self.next.entry(key).or_insert(1);
        loop {
            let name = format!("{base}~{next}");
            *next += 1;
            if self.used.insert(name.to_lowercase()) && !taken(&name) {
                return name;
            }
        }
    }
}

/// Whether two file names differ by no more than case.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Whether `dir` joined with `name` exists but is an entry of another name: the host resolved
/// `name` as the 8.3 alias of a long name (or folds more than [`same_name`] does). Writing there
/// would replace, or merge into, that other entry.
fn is_alias(dir: &Path, name: &str) -> bool {
    let path = dir.join(name);
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return false;
    };
    if !meta.is_symlink() {
        if let Ok(real) = fs::canonicalize(&path) {
            return real
                .file_name()
                .is_none_or(|found| !same_name(&found.to_string_lossy(), name));
        }
    }
    // `canonicalize` would follow a link (or failed): ask the directory for the name instead.
    !fs::read_dir(dir).is_ok_and(|mut entries| {
        entries.any(|e| e.is_ok_and(|e| same_name(&e.file_name().to_string_lossy(), name)))
    })
}

/// `dir` joined with `name`, after checking that `name` is exactly one plain path component and
/// that the result lies directly below `dir`.
fn join_checked(dir: &Path, name: &str) -> Result<PathBuf, Failure> {
    let mut parts = Path::new(name).components();
    let plain =
        matches!(parts.next(), Some(Component::Normal(n)) if n == name) && parts.next().is_none();
    let joined = dir.join(name);
    if !plain || joined.parent() != Some(dir) || !joined.starts_with(dir) {
        return Err(Failure::bad(format!(
            "refusing a name that would leave the output directory: {name:?}"
        )));
    }
    Ok(joined)
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temporary file that is removed unless it was renamed into place.
struct Temp {
    path: PathBuf,
    keep: bool,
}

impl Drop for Temp {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// What was not copied.
#[derive(Default)]
struct Report {
    /// The first [`MAX_SKIPPED`] skips: the path (cut to [`MAX_SHOWN_BYTES`]) and why.
    skipped: Vec<(String, String)>,
    /// How many more there were.
    omitted: u64,
    /// How many of all the skips were failures: any makes the exit code 2.
    errors: u64,
}

impl Report {
    fn skip(&mut self, shown: &str, reason: impl Into<String>) {
        if self.skipped.len() < MAX_SKIPPED {
            self.skipped
                .push((clip(shown, MAX_SHOWN_BYTES), reason.into()));
        } else {
            self.omitted += 1;
        }
    }

    fn error(&mut self, shown: &str, reason: impl Into<String>) {
        self.errors += 1;
        self.skip(shown, reason);
    }
}

/// Why one entry was not copied.
enum Fault {
    /// The entry is bad: record it and go on.
    Entry(String),
    /// A cap on the whole run, the output side or an I/O error of the image: stop.
    Stop(Failure),
}

impl Fault {
    /// For the path the user asked for, which has nothing to go on with.
    fn into_failure(self, shown: &str) -> Failure {
        match self {
            Self::Entry(reason) => Failure::bad(format!("{shown}: {reason}")),
            Self::Stop(failure) => failure,
        }
    }
}

impl From<Failure> for Fault {
    fn from(failure: Failure) -> Self {
        Self::Stop(failure)
    }
}

impl From<Error> for Fault {
    fn from(e: Error) -> Self {
        if e == Error::Source {
            Self::Stop(e.into())
        } else {
            Self::Entry(e.to_string())
        }
    }
}

struct Run<'a, S: ByteSource> {
    volume: &'a Volume<S>,
    limits: &'a Limits,
    files: u64,
    directories: u64,
    streams: u64,
    /// The bytes of the files copied.
    bytes: u64,
    /// The bytes written, those of removed partial files too: what `--max-total` bounds.
    written: u64,
    visits: u64,
    report: Report,
    buf: Vec<u8>,
}

fn io_failure(what: &str, path: &Path, e: &std::io::Error) -> Failure {
    Failure::io(format!("{what} {}: {e}", path.display()))
}

/// Move the finished temporary file onto `target`. `rename` replaces an existing file on every
/// host, and leaves it as it was when it fails, so nothing is removed first.
fn replace(tmp: &Path, target: &Path) -> std::io::Result<()> {
    fs::rename(tmp, target)
}

/// Count the entries of one directory against [`MAX_VISITS`], DOS twins included.
fn count_visits(visits: &mut u64, listing: &Listing) -> Result<(), Failure> {
    *visits = visits.saturating_add(listing.entries);
    if *visits > MAX_VISITS {
        return Err(Failure::bad(format!(
            "more than {MAX_VISITS} directory entries visited"
        )));
    }
    Ok(())
}

impl<S: ByteSource> Run<'_, S> {
    /// Whether one more file or directory is allowed.
    fn check_count(&self) -> Result<(), Failure> {
        if self.files >= self.limits.max_files {
            return Err(Failure::bad(format!(
                "more than {} files and directories; pass --max-files to raise the cap",
                self.limits.max_files
            )));
        }
        Ok(())
    }

    fn make_dir(&mut self, path: &Path) -> Result<(), Failure> {
        self.check_count()?;
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                return Err(Failure::bad(format!(
                    "{} exists and is not a directory",
                    path.display()
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(path).map_err(|e| io_failure("cannot create", path, &e))?;
            }
            Err(e) => return Err(io_failure("cannot stat", path, &e)),
        }
        self.files += 1;
        self.directories += 1;
        Ok(())
    }

    /// Copy the `$DATA` stream `stream_name` of record `index` to `target`. A file without an
    /// unnamed stream is written empty.
    fn write_file(
        &mut self,
        index: u64,
        stream_name: &str,
        target: &Path,
        shown: &str,
    ) -> Result<(), Fault> {
        match fs::symlink_metadata(target) {
            Ok(m) => {
                if !self.limits.force {
                    return Err(Failure::bad(format!(
                        "{} exists; pass --force to overwrite",
                        target.display()
                    ))
                    .into());
                }
                if m.is_dir() {
                    return Err(Failure::bad(format!(
                        "{} exists and is a directory",
                        target.display()
                    ))
                    .into());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_failure("cannot stat", target, &e).into()),
        }
        self.check_count()?;
        let stream = self.volume.stream_of(index, AttrType::Data, stream_name)?;
        if stream.is_none() && !stream_name.is_empty() {
            return Err(Error::Corrupt("stream vanished").into());
        }
        let size = stream.as_ref().map_or(0, ntfskit::volume::Stream::size);
        if size > self.limits.max_file {
            return Err(Fault::Entry(format!(
                "{size} bytes, over the cap of {}; pass --max {size} (or more) to copy it",
                self.limits.max_file
            )));
        }
        if self.written.saturating_add(size) > self.limits.max_total {
            return Err(Failure::bad(format!(
                "{shown}: the total would pass the cap of {} bytes; pass --max-total to raise it",
                self.limits.max_total
            ))
            .into());
        }
        let dir = target.parent().unwrap_or_else(|| Path::new("."));
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = dir.join(format!(".ntfskit-tmp-{}-{n}", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| io_failure("cannot create", &tmp_path, &e))?;
        let mut temp = Temp {
            path: tmp_path,
            keep: false,
        };
        if let Some(stream) = &stream {
            let mut position = 0u64;
            while position < size {
                let n = self
                    .buf
                    .len()
                    .min(usize::try_from(size - position).unwrap_or(usize::MAX));
                stream.read_at(self.volume.source(), position, &mut self.buf[..n])?;
                file.write_all(&self.buf[..n])
                    .map_err(|e| io_failure("cannot write", &temp.path, &e))?;
                position += n as u64;
                self.written = self.written.saturating_add(n as u64);
            }
        }
        file.flush()
            .map_err(|e| io_failure("cannot write", &temp.path, &e))?;
        drop(file);
        replace(&temp.path, target).map_err(|e| io_failure("cannot create", target, &e))?;
        temp.keep = true;
        self.files += 1;
        self.bytes += size;
        Ok(())
    }

    /// Record a bad entry and go on; pass on what stops the run.
    fn settle(&mut self, result: Result<(), Fault>, shown: &str) -> Result<(), Failure> {
        match result {
            Ok(()) => Ok(()),
            Err(Fault::Entry(reason)) => {
                self.report.error(shown, reason);
                Ok(())
            }
            Err(Fault::Stop(failure)) => Err(failure),
        }
    }

    /// Write the named streams of `owner` into `dest`, each to a file `<base>~<stream>`.
    fn write_streams(
        &mut self,
        owner: &Pending,
        dest: &Path,
        used: &mut Names,
    ) -> Result<(), Failure> {
        let facts = self
            .volume
            .read_record(owner.index)
            .and_then(|record| facts::gather(self.volume, owner.index, &record, Want::Streams));
        let facts = match facts {
            Ok(facts) => facts,
            Err(Error::Source) => return Err(Error::Source.into()),
            Err(e) => {
                let reason = format!("named streams unreadable: {e}");
                self.report.error(&owner.shown, reason);
                return Ok(());
            }
        };
        for stream in facts.streams.iter().filter(|s| !s.name.is_empty()) {
            let shown = format!("{}:{}", owner.shown, stream.name);
            if !stream.exact_name {
                self.report.error(&shown, "stream name is not valid UTF-16");
                continue;
            }
            let wanted = format!("{}~{}", owner.base, stream.name);
            let name = used.claim(&wanted, |n| is_alias(dest, n));
            let target = join_checked(dest, &name)?;
            let result = self.write_file(owner.index, &stream.name, &target, &shown);
            if result.is_ok() {
                self.streams += 1;
            }
            self.settle(result, &shown)?;
        }
        Ok(())
    }

    /// Copy the entries of directory `dir_index` into `dest`, then the streams of `pending` and
    /// of those entries. A [`Fault::Entry`] means this directory could not be listed.
    fn walk(
        &mut self,
        dir_index: u64,
        dest: &Path,
        shown: &str,
        stack: &mut Vec<u64>,
        mut pending: Vec<Pending>,
    ) -> Result<(), Fault> {
        if stack.len() >= MAX_DEPTH {
            return Err(Fault::Entry(format!(
                "directories nested deeper than {MAX_DEPTH}"
            )));
        }
        let directory = Directory::open(self.volume, dir_index)?;
        let listing = children(&directory)?;
        count_visits(&mut self.visits, &listing)?;
        let mut used = Names::default();
        for child in listing.children {
            self.copy_child(
                &child,
                dir_index,
                dest,
                shown,
                &mut used,
                stack,
                &mut pending,
            )?;
        }
        for owner in &pending {
            self.write_streams(owner, dest, &mut used)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // the state of one directory of the walk
    fn copy_child(
        &mut self,
        child: &Child,
        dir_index: u64,
        dest: &Path,
        shown: &str,
        used: &mut Names,
        stack: &mut Vec<u64>,
        pending: &mut Vec<Pending>,
    ) -> Result<(), Failure> {
        let index = child.reference.index();
        let child_shown = format!("{}\\{}", shown.trim_end_matches('\\'), child.name);
        if index == dir_index || stack.contains(&index) {
            // The `.` entry of a root names the directory itself; any other loop is noted.
            if child.name != "." {
                self.report.skip(&child_shown, "directory loop");
            }
            return Ok(());
        }
        if child.flags & FLAG_REPARSE != 0 {
            self.report.skip(&child_shown, "reparse point");
            return Ok(());
        }
        let record = match self.volume.read_record(index) {
            Ok(record) => record,
            Err(Error::Source) => return Err(Error::Source.into()),
            Err(e) => {
                let reason = format!("record unreadable: {e}");
                self.report.error(&child_shown, reason);
                return Ok(());
            }
        };
        if child.reference.check_against(&record).is_err() {
            self.report.error(&child_shown, "stale file reference");
            return Ok(());
        }
        if !record.in_use() {
            self.report.error(&child_shown, "record not in use");
            return Ok(());
        }
        match facts::has_reparse(self.volume, index, &record) {
            Ok(false) => {}
            Ok(true) => {
                self.report.skip(&child_shown, "reparse point");
                return Ok(());
            }
            Err(e) => return self.settle(Err(e.into()), &child_shown),
        }
        let name = used.claim(&child.name, |n| is_alias(dest, n));
        let target = join_checked(dest, &name)?;
        if self.limits.streams {
            pending.push(Pending {
                index,
                base: name,
                shown: child_shown.clone(),
            });
        }
        let result = if record.is_directory() {
            self.make_dir(&target)?;
            stack.push(dir_index);
            let result = self.walk(index, &target, &child_shown, stack, Vec::new());
            stack.pop();
            result
        } else {
            self.write_file(index, "", &target, &child_shown)
        };
        self.settle(result, &child_shown)
    }
}

pub fn extract<S: ByteSource>(
    volume: &Volume<S>,
    path_text: &str,
    outdir: &Path,
    limits: &Limits,
    json: bool,
) -> Result<(), Failure> {
    let upcase = load_upcase(volume);
    let resolved = resolve_or_fail(volume, &upcase, path_text)?;
    fs::create_dir_all(outdir).map_err(|e| io_failure("cannot create", outdir, &e))?;
    let mut run = Run {
        volume,
        limits,
        files: 0,
        directories: 0,
        streams: 0,
        bytes: 0,
        written: 0,
        visits: 0,
        report: Report::default(),
        buf: vec![0u8; CHUNK],
    };
    let last = path_text
        .split(['\\', '/'])
        .rfind(|part| !part.is_empty() && *part != ".");
    let shown = format!("\\{}", path_text.trim_matches(['\\', '/']));
    match last {
        None => {
            // The root: its entries go straight into the output directory.
            let pending = if limits.streams {
                vec![Pending {
                    index: resolved.index,
                    base: String::new(),
                    shown: "\\".to_owned(),
                }]
            } else {
                Vec::new()
            };
            run.walk(resolved.index, outdir, "\\", &mut Vec::new(), pending)
                .map_err(|f| f.into_failure("\\"))?;
        }
        Some(part) => {
            let mut used = Names::default();
            let base = used.claim(part, |n| is_alias(outdir, n));
            let target = join_checked(outdir, &base)?;
            if resolved.record.is_directory() {
                run.make_dir(&target)?;
                run.walk(resolved.index, &target, &shown, &mut Vec::new(), Vec::new())
                    .map_err(|f| f.into_failure(&shown))?;
            } else {
                run.write_file(resolved.index, "", &target, &shown)
                    .map_err(|f| f.into_failure(&shown))?;
            }
            if limits.streams {
                let owner = Pending {
                    index: resolved.index,
                    base,
                    shown,
                };
                run.write_streams(&owner, outdir, &mut used)?;
            }
        }
    }
    finish(&run, outdir, json)
}

/// Print what was done; an error when any entry could not be copied.
fn finish<S: ByteSource>(run: &Run<'_, S>, outdir: &Path, json: bool) -> Result<(), Failure> {
    let &Run {
        directories,
        streams,
        bytes,
        ref report,
        ..
    } = run;
    // `run.files` counts directories and stream files too; report the three apart.
    let files = run.files - directories - streams;
    if json {
        let items: Vec<String> = report
            .skipped
            .iter()
            .map(|(p, r)| Obj::new().str("path", p).str("reason", r).finish())
            .collect();
        let mut doc = Obj::new()
            .str("outdir", &outdir.to_string_lossy())
            .num("files", files);
        if run.limits.streams {
            doc = doc.num("streams", streams);
        }
        let doc = doc
            .num("directories", directories)
            .num("bytes", bytes)
            .raw("skipped", &json::array(&items))
            .num("skipped_omitted", report.omitted)
            .finish();
        emit(&format!("{doc}\n"))?;
    } else {
        for (p, r) in &report.skipped {
            eprintln!("ntfskit: skipped {}: {}", escape(p), escape(r));
        }
        if report.omitted > 0 {
            eprintln!(
                "ntfskit: {} more skipped entries not listed",
                report.omitted
            );
        }
        let counted = if run.limits.streams {
            format!("{files} files, {streams} named streams")
        } else {
            format!("{files} files")
        };
        emit(&format!(
            "extracted {counted} and {directories} directories ({bytes} bytes) to {}\n",
            escape(&outdir.to_string_lossy())
        ))?;
    }
    if report.errors > 0 {
        return Err(Failure::bad(format!(
            "{} entries could not be extracted (see the skipped entries)",
            report.errors
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_neutralizes_hostile_names() {
        for (input, expected) in [
            ("plain.txt", "plain.txt"),
            ("..", "__"),
            (".", "_"),
            ("", "_"),
            ("a/b\\c", "a_b_c"),
            ("C:evil", "C_evil"),
            ("trail. .", "trail___"),
            ("nul", "_nul"),
            ("COM1.txt", "_COM1.txt"),
            ("com10", "com10"),
            ("a\u{0}b\u{1f}c", "a_b_c"),
            ("q?*<>|\"", "q______"),
            ("caf\u{e9}\u{fffd}", "caf\u{e9}\u{fffd}"),
        ] {
            assert_eq!(sanitize(input), expected, "{input:?}");
        }
        assert_eq!(sanitize(&"x".repeat(1000)).len(), MAX_NAME_BYTES);
    }

    #[test]
    fn sanitize_neutralizes_bidi_controls_and_more_device_names() {
        for (input, expected) in [
            ("a\u{202e}txt.exe", "a_txt.exe"),
            ("a\u{200e}\u{200f}\u{2066}\u{2069}\u{202a}b", "a_____b"),
            ("COM\u{b9}", "_COM\u{b9}"),
            ("com\u{b2}.txt", "_com\u{b2}.txt"),
            ("COM\u{b3}", "_COM\u{b3}"),
            ("LPT\u{b9}", "_LPT\u{b9}"),
            ("lpt\u{b2}", "_lpt\u{b2}"),
            ("LPT\u{b3}", "_LPT\u{b3}"),
            ("CONIN$", "_CONIN$"),
            ("conout$.log", "_conout$.log"),
        ] {
            assert_eq!(sanitize(input), expected, "{input:?}");
        }
    }

    #[test]
    fn a_name_the_host_takes_is_not_claimed() {
        // As a host with 8.3 names would answer once `longfilename.txt` is there.
        let taken = |name: &str| name.eq_ignore_ascii_case("LONGFI~1.TXT");
        let mut names = Names::default();
        assert_eq!(names.claim("longfilename.txt", taken), "longfilename.txt");
        assert_eq!(names.claim("LONGFI~1.TXT", taken), "LONGFI~1.TXT~1");
        assert_eq!(names.claim("longfi~1.txt", taken), "longfi~1.txt~2");
    }

    #[test]
    fn only_a_difference_of_case_is_the_same_name() {
        assert!(same_name("Caf\u{c9}.TXT", "caf\u{e9}.txt"));
        assert!(!same_name("longfilename.txt", "LONGFI~1.TXT"));
    }

    #[test]
    fn an_existing_entry_of_the_same_name_is_not_an_alias() {
        let dir = std::env::temp_dir().join(format!("ntfskit-cli-alias-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Plain.txt"), b"x").unwrap();
        assert!(!is_alias(&dir, "Plain.txt"));
        assert!(!is_alias(&dir, "PLAIN.TXT"));
        assert!(!is_alias(&dir, "absent"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn many_equal_names_are_claimed_in_linear_time() {
        let start = std::time::Instant::now();
        let mut names = Names::default();
        for i in 0..50_000u32 {
            let name = names.claim("same", |_| false);
            if i == 49_999 {
                assert_eq!(name, "same~49999");
            }
            if i % 100 == 0 {
                assert!(start.elapsed().as_secs() < 10, "slow after {i} names");
            }
        }
    }

    #[test]
    fn a_name_claimed_as_a_suffix_is_skipped() {
        let mut names = Names::default();
        for (wanted, got) in [("a~1", "a~1"), ("a", "a"), ("A", "A~2"), ("a", "a~3")] {
            assert_eq!(names.claim(wanted, |_| false), got);
        }
    }

    #[test]
    fn the_report_keeps_the_first_entries_and_counts_the_rest() {
        let mut report = Report::default();
        let long = "p".repeat(5000);
        for i in 0..MAX_SKIPPED + 50 {
            report.skip(&format!("{i}\\{long}"), "reparse point");
        }
        assert_eq!(report.skipped.len(), MAX_SKIPPED);
        assert_eq!(report.omitted, 50);
        assert!(report.skipped[0].0.starts_with("0\\"));
        assert!(
            report
                .skipped
                .iter()
                .all(|(p, _)| p.len() <= MAX_SHOWN_BYTES + 3)
        );
    }

    #[test]
    fn every_listed_entry_counts_as_a_visit() {
        // Three entries in the index, none of them shown.
        let listing = Listing {
            children: Vec::new(),
            entries: 3,
        };
        let mut visits = MAX_VISITS - 3;
        assert!(count_visits(&mut visits, &listing).is_ok());
        assert_eq!(visits, MAX_VISITS);
        assert!(count_visits(&mut visits, &listing).is_err());
    }

    #[test]
    fn a_failed_replace_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("ntfskit-cli-replace-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (tmp, target) = (dir.join("tmp"), dir.join("target"));
        fs::write(&target, b"old").unwrap();
        assert!(
            replace(&tmp, &target).is_err(),
            "there is no temporary file"
        );
        assert_eq!(fs::read(&target).unwrap(), b"old");
        fs::write(&tmp, b"new").unwrap();
        replace(&tmp, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn join_refuses_anything_but_one_plain_component() {
        let dir = Path::new("out");
        assert!(join_checked(dir, "ok").is_ok());
        for bad in ["..", ".", "a/b", "/abs", "", "a\\b"] {
            // On Windows `\` separates; on Unix it is a file name character, which `sanitize`
            // removes before the join anyway. The others fail on every host.
            if bad == "a\\b" && !cfg!(windows) {
                continue;
            }
            assert!(join_checked(dir, bad).is_err(), "{bad:?}");
        }
    }
}
