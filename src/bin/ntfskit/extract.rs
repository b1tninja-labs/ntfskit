//! `extract`: copy a file or a directory tree out of the volume into a local directory.
//!
//! The volume is only read. Every name that reaches the host file system is sanitized (see
//! [`sanitize`]) and joined with a check that the result is one plain component below its
//! directory, so nothing can leave the output directory by construction. Reparse points are
//! never followed. With `--streams`, each named `$DATA` stream is a file `<name>~<stream>`,
//! sanitized like any name, under the same caps; the files of a directory claim their names
//! before its stream files do. A stream is opened by its stored UTF-16 units; in the host name
//! (and in messages) an unpaired surrogate is U+FFFD, as in every other name, and names that
//! then collide get `~N`. Each file is written to a temporary name in its destination directory and
//! renamed when complete, so a failed copy leaves no partial file. Caps bound the depth, the
//! number of entries, the bytes of each file and the bytes in all; the data moves in 1 MiB
//! chunks.
//!
//! A bad entry (unreadable, torn, encrypted, unsupported, over the per-file cap, nested too
//! deep) is recorded as a skip and the walk goes on; the run then ends with exit code 2. The
//! caps on the whole run (bytes, files, entries visited), a failure of the output side and an
//! I/O error of the image stop at once. A stale file reference and a record not in use are bad
//! entries too: something listed was not copied. Policy skips
//! (reparse points, directory loops) do not change the exit code.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use ntfskit::attr::AttrType;
use ntfskit::dir::Directory;
use ntfskit::path::{self, FLAG_REPARSE};
use ntfskit::volume::Volume;
use ntfskit::{ByteSource, Error};

use crate::cmd::{CHUNK, Child, Listing, children, load_upcase};
use crate::facts::{self, ReparseCache, Want};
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
/// The most files and directories of one directory whose named streams wait to be written
/// (`--streams`). Each costs at most about 1 KB, so the list stays near 100 MB; a directory with
/// more entries stops the run (exit 2) instead of growing without bound.
pub const MAX_PENDING: usize = 100_000;
/// How many attempts at a free temporary name before giving up.
const TEMP_TRIES: u32 = 1000;
/// The prefix of the temporary names, reserved in [`sanitize`].
const TEMP_PREFIX: &str = ".ntfskit-tmp-";

/// The caps and switches of one run.
pub struct Limits {
    pub max_file: u64,
    pub max_total: u64,
    pub max_files: u64,
    pub force: bool,
    /// Also write named `$DATA` streams.
    pub streams: bool,
}

/// A file or directory whose named streams are still to be written beside it. It holds the
/// volume path as the parent's text (shared by all the entries of a directory) and the entry's
/// own name, so a directory of many entries does not copy its long path into each.
struct Pending {
    index: u64,
    /// The host name of the file or directory (empty for the root).
    base: String,
    /// The volume path of the directory holding the entry, or of the entry itself when `leaf` is `None`.
    parent: Rc<str>,
    /// The entry's name on the volume.
    leaf: Option<Box<str>>,
}

impl Pending {
    fn child(index: u64, base: String, parent: &Rc<str>, leaf: &str) -> Self {
        Self {
            index,
            base,
            parent: Rc::clone(parent),
            leaf: Some(leaf.into()),
        }
    }

    fn whole(index: u64, base: String, shown: &str) -> Self {
        Self {
            index,
            base,
            parent: shown.into(),
            leaf: None,
        }
    }

    /// The volume path, built when a message or a stream file needs it.
    fn shown(&self) -> String {
        match &self.leaf {
            None => self.parent.to_string(),
            Some(leaf) => format!("{}\\{leaf}", self.parent.trim_end_matches('\\')),
        }
    }
}

/// Add `item` unless `cap` entries wait already.
fn push_pending(pending: &mut Vec<Pending>, item: Pending, cap: usize) -> Result<(), Failure> {
    if pending.len() >= cap {
        return Err(Failure::bad(format!(
            "more than {cap} entries in one directory with --streams; extract a subdirectory or leave --streams out"
        )));
    }
    pending.push(item);
    Ok(())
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

/// A name safe to create on any host: control characters, bidirectional controls, invisible
/// formatting characters (see [`is_unsafe`]) and `<>:"/\|?*` become `_`; a name that starts
/// with the temporary prefix (any case) gets a leading `_`; a trailing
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
    if s.to_ascii_lowercase().starts_with(TEMP_PREFIX) {
        s.insert(0, '_');
    }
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
    reparse: ReparseCache,
}

fn io_failure(what: &str, path: &Path, e: &std::io::Error) -> Failure {
    Failure::io(format!("{what} {}: {e}", path.display()))
}

/// Move the finished temporary file onto `target`. `rename` replaces an existing file on every
/// host, and leaves it as it was when it fails, so nothing is removed first.
fn replace(tmp: &Path, target: &Path) -> std::io::Result<()> {
    fs::rename(tmp, target)
}

/// Put the finished temporary file at `target`. With `force`, an existing file is replaced.
/// Without it nothing is: the file is linked in (which fails with `AlreadyExists` if `target`
/// exists, atomically) and the temporary name is removed. Where hard links are not supported,
/// a check right before the rename is all there is, and a file created between the check and
/// the rename is replaced.
fn publish(tmp: &Path, target: &Path, force: bool) -> std::io::Result<()> {
    publish_with(tmp, target, force, |from, to| fs::hard_link(from, to))
}

fn publish_with(
    tmp: &Path,
    target: &Path,
    force: bool,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if force {
        return replace(tmp, target);
    }
    match link(tmp, target) {
        Ok(()) => {
            let _ = fs::remove_file(tmp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => {
            if fs::symlink_metadata(target).is_ok() {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            replace(tmp, target)
        }
    }
}

/// Create a new file with a temporary name in `dir`, skipping names already taken.
fn create_temp(dir: &Path) -> Result<(fs::File, PathBuf), Failure> {
    let mut last = None;
    for _ in 0..TEMP_TRIES {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{TEMP_PREFIX}{}-{n}", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(path),
            Err(e) => return Err(io_failure("cannot create", &path, &e)),
        }
    }
    Err(Failure::io(format!(
        "no free temporary name in {} (last tried {})",
        dir.display(),
        last.map_or_else(String::new, |p| p.display().to_string())
    )))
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

    /// Copy the `$DATA` stream named by the UTF-16 units `stream_name` of record `index` to `target`. A file without an
    /// unnamed stream is written empty.
    fn write_file(
        &mut self,
        index: u64,
        stream_name: &[u16],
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
        let stream = self
            .volume
            .stream_of_units(index, AttrType::Data, stream_name)?;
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
        let (mut file, tmp_path) = create_temp(dir)?;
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
        publish(&temp.path, target, self.limits.force).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Failure::bad(format!(
                    "{} exists; pass --force to overwrite",
                    target.display()
                ))
            } else {
                io_failure("cannot create", target, &e)
            }
        })?;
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
                self.report.error(&owner.shown(), reason);
                return Ok(());
            }
        };
        for stream in facts.streams.iter().filter(|s| !s.name.is_empty()) {
            let shown = format!("{}:{}", owner.shown(), stream.name);
            let wanted = format!("{}~{}", owner.base, stream.name);
            let name = used.claim(&wanted, |n| is_alias(dest, n));
            let target = join_checked(dest, &name)?;
            let result = self.write_file(owner.index, &stream.units, &target, &shown);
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
        let parent: Rc<str> = if self.limits.streams {
            shown.into()
        } else {
            "".into()
        };
        for child in listing.children {
            self.copy_child(
                &child,
                dir_index,
                dest,
                (shown, &parent),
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
        (shown, parent): (&str, &Rc<str>),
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
        match self.reparse.has_reparse(self.volume, index, &record) {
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
            push_pending(
                pending,
                Pending::child(index, name, parent, &child.name),
                MAX_PENDING,
            )?;
        }
        let result = if record.is_directory() {
            self.make_dir(&target)?;
            stack.push(dir_index);
            let result = self.walk(index, &target, &child_shown, stack, Vec::new());
            stack.pop();
            result
        } else {
            self.write_file(index, &[], &target, &child_shown)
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
    let resolved = match path::resolve(volume, &upcase, path_text) {
        Ok(Some(resolved)) => Some(resolved),
        Ok(None) => {
            return Err(Failure::bad(format!(
                "no such file or directory: {path_text}"
            )));
        }
        // The path named a reparse point (or went through one): the same policy as for the
        // children, skip and report, when everything above the last component resolves.
        Err(e)
            if e == Error::Unsupported("reparse point")
                && parent_resolves(volume, &upcase, path_text) =>
        {
            None
        }
        Err(e) => return Err(e.into()),
    };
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
        reparse: ReparseCache::default(),
    };
    let last = path_text
        .split(['\\', '/'])
        .rfind(|part| !part.is_empty() && *part != ".");
    let shown = format!("\\{}", path_text.trim_matches(['\\', '/']));
    let Some(resolved) = resolved else {
        run.report.skip(&shown, "reparse point");
        return finish(&run, outdir, json);
    };
    match last {
        None => {
            // The root: its entries go straight into the output directory.
            let pending = if limits.streams {
                vec![Pending::whole(resolved.index, String::new(), "\\")]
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
            match run
                .reparse
                .has_reparse(volume, resolved.index, &resolved.record)
            {
                Ok(false) => {}
                Ok(true) => {
                    run.report.skip(&shown, "reparse point");
                    return finish(&run, outdir, json);
                }
                Err(e) => return Err(Fault::from(e).into_failure(&shown)),
            }
            if resolved.record.is_directory() {
                run.make_dir(&target)?;
                run.walk(resolved.index, &target, &shown, &mut Vec::new(), Vec::new())
                    .map_err(|f| f.into_failure(&shown))?;
            } else {
                run.write_file(resolved.index, &[], &target, &shown)
                    .map_err(|f| f.into_failure(&shown))?;
            }
            if limits.streams {
                let owner = Pending::whole(resolved.index, base, &shown);
                run.write_streams(&owner, outdir, &mut used)?;
            }
        }
    }
    finish(&run, outdir, json)
}

/// Whether the path without its last component resolves (to anything), so that a reparse point
/// reported for the path is the last component itself.
fn parent_resolves<S: ByteSource>(
    volume: &Volume<S>,
    upcase: &ntfskit::path::UpCase,
    path_text: &str,
) -> bool {
    let mut parts: Vec<&str> = path_text
        .split(['\\', '/'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    parts.pop();
    matches!(
        path::resolve(volume, upcase, &parts.join("\\")),
        Ok(Some(_))
    )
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
    fn sanitize_replaces_invisible_characters_and_reserves_the_temp_prefix() {
        for (input, expected) in [
            ("a\u{2028}b\u{2029}c", "a_b_c"),
            ("a\u{200b}\u{200c}\u{200d}b", "a___b"),
            ("a\u{2060}\u{2064}b\u{feff}c\u{ad}d", "a__b_c_d"),
            ("a\u{e0041}\u{e007f}b", "a__b"),
            // An emoji sequence loses its joiner: the parts stay, the join is `_`.
            ("\u{1f468}\u{200d}\u{1f469}", "\u{1f468}_\u{1f469}"),
            (".ntfskit-tmp-1-2", "_.ntfskit-tmp-1-2"),
            (".NtfsKit-TMP-9", "_.NtfsKit-TMP-9"),
            (".ntfskit-tmp", ".ntfskit-tmp"),
        ] {
            assert_eq!(sanitize(input), expected, "{input:?}");
        }
    }

    #[test]
    fn a_pending_entry_shares_its_parents_path() {
        let parent: Rc<str> = format!("\\{}", "p".repeat(48_000)).into();
        let items: Vec<Pending> = (0..1000u64)
            .map(|i| Pending::child(i, format!("n{i}"), &parent, &format!("n{i}")))
            .collect();
        assert_eq!(
            Rc::strong_count(&parent),
            1001,
            "the path is shared, not copied"
        );
        let own: usize = items
            .iter()
            .map(|p| p.base.len() + p.leaf.as_ref().map_or(0, |l| l.len()))
            .sum();
        assert!(own < 1000 * 16, "{own} bytes of text of its own");
        assert!(std::mem::size_of::<Pending>() <= 80);
        assert_eq!(items[7].shown(), format!("{parent}\\n7"));
        let root: Rc<str> = "\\".into();
        assert_eq!(Pending::child(1, String::new(), &root, "a").shown(), "\\a");
        assert_eq!(Pending::whole(1, String::new(), "\\x\\y").shown(), "\\x\\y");
    }

    #[test]
    fn pending_owners_are_capped() {
        let parent: Rc<str> = "\\".into();
        let mut pending = Vec::new();
        for i in 0..3u64 {
            push_pending(
                &mut pending,
                Pending::child(i, String::new(), &parent, "a"),
                3,
            )
            .unwrap();
        }
        let err = push_pending(
            &mut pending,
            Pending::child(9, String::new(), &parent, "a"),
            3,
        );
        assert!(err.is_err());
        assert_eq!(pending.len(), 3);
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ntfskit-cli-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_file_that_appears_before_the_publish_is_not_replaced() {
        let dir = scratch("publish");
        let (tmp, target) = (dir.join("tmp"), dir.join("target"));
        fs::write(&tmp, b"new").unwrap();
        // The target is created after the early check and the copy, right before the publish.
        fs::write(&target, b"theirs").unwrap();
        let e = publish(&tmp, &target, false).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&target).unwrap(), b"theirs");
        assert!(
            tmp.exists(),
            "the temporary file is left for its guard to remove"
        );
        // `--force` replaces it.
        publish(&tmp, &target, true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        // An absent target gets the file and the temporary name is gone.
        fs::write(&tmp, b"again").unwrap();
        fs::remove_file(&target).unwrap();
        publish(&tmp, &target, false).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"again");
        assert!(!tmp.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_hard_links_the_publish_rechecks_and_renames() {
        let dir = scratch("nolink");
        let (tmp, target) = (dir.join("tmp"), dir.join("target"));
        let no_links = |_: &Path, _: &Path| -> std::io::Result<()> {
            Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
        };
        fs::write(&tmp, b"new").unwrap();
        publish_with(&tmp, &target, false, no_links).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        fs::write(&tmp, b"newer").unwrap();
        let e = publish_with(&tmp, &target, false, no_links).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&target).unwrap(), b"new");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_taken_temporary_name_is_skipped() {
        let dir = scratch("tmpname");
        let pid = std::process::id();
        // Leftovers of a killed run, for the next counter values and a few after.
        let next = TEMP_COUNTER.load(Ordering::Relaxed);
        for n in next..next + 5 {
            fs::write(dir.join(format!("{TEMP_PREFIX}{pid}-{n}")), b"stale").unwrap();
        }
        let (file, path) = create_temp(&dir).unwrap();
        drop(file);
        assert_eq!(
            fs::read(&path).unwrap(),
            b"",
            "a fresh file, not a stale one"
        );
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(TEMP_PREFIX)
        );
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
