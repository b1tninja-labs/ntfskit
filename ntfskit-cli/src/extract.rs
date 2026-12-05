//! `extract`: copy a file or a directory tree out of the volume into a local directory.
//!
//! The volume is only read. Every name that reaches the host file system is sanitized (see
//! [`sanitize`]) and joined with a check that the result is one plain component below its
//! directory, so nothing can leave the output directory by construction. Reparse points are
//! never followed. Each file is written to a temporary name in its destination directory and
//! renamed when complete, so a failed copy leaves no partial file. Caps bound the depth, the
//! number of entries, the bytes of each file and the bytes in all; the data moves in 1 MiB
//! chunks.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ntfskit::attr::{self, AttrType};
use ntfskit::dir::Directory;
use ntfskit::path::FLAG_REPARSE;
use ntfskit::volume::Volume;
use ntfskit::{ByteSource, Error};

use crate::cmd::{CHUNK, Child, children, load_upcase, resolve_or_fail};
use crate::json::{self, Obj};
use crate::{Failure, emit};

/// The deepest directory nesting extracted.
pub const MAX_DEPTH: usize = 64;
/// The most directory entries looked at, whatever becomes of them.
const MAX_VISITS: u64 = 1_000_000;
/// The longest sanitized name, in bytes (most host file systems allow 255).
const MAX_NAME_BYTES: usize = 200;

/// The caps and switches of one run.
pub struct Limits {
    pub max_file: u64,
    pub max_total: u64,
    pub max_files: u64,
    pub force: bool,
}

/// Windows device names, refused as file names on that host and renamed everywhere.
fn reserved(stem: &str) -> bool {
    let upper = stem.trim_end_matches(' ').to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|p| {
            upper
                .strip_prefix(p)
                .is_some_and(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit())
        })
}

/// A name safe to create on any host: control characters and `<>:"/\|?*` become `_`; a trailing
/// dot or space becomes `_` (so `.` and `..` are never produced); a Windows device name gets a
/// leading `_`; an empty name becomes `_`; a very long name is cut. Unpaired surrogates were
/// already U+FFFD when the name was decoded.
pub fn sanitize(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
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

struct Run<'a, S: ByteSource> {
    volume: &'a Volume<S>,
    limits: &'a Limits,
    files: u64,
    directories: u64,
    bytes: u64,
    visits: u64,
    skipped: Vec<(String, String)>,
    buf: Vec<u8>,
}

fn io_failure(what: &str, path: &Path, e: &std::io::Error) -> Failure {
    Failure::io(format!("{what} {}: {e}", path.display()))
}

fn has_reparse_attribute(record: &ntfskit::record::FileRecord) -> Result<bool, Error> {
    for item in attr::walk(record.attributes_region()) {
        if item?.attr_type() == AttrType::ReparsePoint {
            return Ok(true);
        }
    }
    Ok(false)
}

impl<S: ByteSource> Run<'_, S> {
    fn count_entry(&mut self) -> Result<(), Failure> {
        self.files += 1;
        if self.files > self.limits.max_files {
            return Err(Failure::bad(format!(
                "more than {} files and directories; pass --max-files to raise the cap",
                self.limits.max_files
            )));
        }
        Ok(())
    }

    fn make_dir(&mut self, path: &Path) -> Result<(), Failure> {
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
        self.count_entry()?;
        self.directories += 1;
        Ok(())
    }

    fn write_file(&mut self, index: u64, target: &Path, shown: &str) -> Result<(), Failure> {
        match fs::symlink_metadata(target) {
            Ok(m) => {
                if !self.limits.force {
                    return Err(Failure::bad(format!(
                        "{} exists; pass --force to overwrite",
                        target.display()
                    )));
                }
                if m.is_dir() {
                    return Err(Failure::bad(format!(
                        "{} exists and is a directory",
                        target.display()
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_failure("cannot stat", target, &e)),
        }
        self.count_entry()?;
        let stream = self.volume.stream_of(index, AttrType::Data, "")?;
        let size = stream.as_ref().map_or(0, ntfskit::volume::Stream::size);
        if size > self.limits.max_file {
            return Err(Failure::bad(format!(
                "{shown}: {size} bytes, over the cap of {}; pass --max {size} (or more) to copy it",
                self.limits.max_file
            )));
        }
        if self.bytes.saturating_add(size) > self.limits.max_total {
            return Err(Failure::bad(format!(
                "{shown}: the total would pass the cap of {} bytes; pass --max-total to raise it",
                self.limits.max_total
            )));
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
            }
        }
        file.flush()
            .map_err(|e| io_failure("cannot write", &temp.path, &e))?;
        drop(file);
        if self.limits.force && fs::symlink_metadata(target).is_ok() {
            fs::remove_file(target).map_err(|e| io_failure("cannot replace", target, &e))?;
        }
        fs::rename(&temp.path, target).map_err(|e| io_failure("cannot create", target, &e))?;
        temp.keep = true;
        self.bytes += size;
        Ok(())
    }

    fn skip(&mut self, shown: &str, reason: impl Into<String>) {
        self.skipped.push((shown.to_owned(), reason.into()));
    }

    /// Copy the entries of directory `dir_index` into `dest`.
    fn walk(
        &mut self,
        dir_index: u64,
        dest: &Path,
        shown: &str,
        stack: &mut Vec<u64>,
    ) -> Result<(), Failure> {
        if stack.len() >= MAX_DEPTH {
            return Err(Failure::bad(format!(
                "{shown}: directories nested deeper than {MAX_DEPTH}"
            )));
        }
        let directory = Directory::open(self.volume, dir_index)?;
        let mut used: HashSet<String> = HashSet::new();
        for child in children(&directory)? {
            self.visits += 1;
            if self.visits > MAX_VISITS {
                return Err(Failure::bad(format!(
                    "more than {MAX_VISITS} directory entries visited"
                )));
            }
            self.copy_child(&child, dir_index, dest, shown, &mut used, stack)?;
        }
        Ok(())
    }

    fn copy_child(
        &mut self,
        child: &Child,
        dir_index: u64,
        dest: &Path,
        shown: &str,
        used: &mut HashSet<String>,
        stack: &mut Vec<u64>,
    ) -> Result<(), Failure> {
        let index = child.reference.index();
        let child_shown = format!("{}\\{}", shown.trim_end_matches('\\'), child.name);
        if index == dir_index || stack.contains(&index) {
            // The `.` entry of a root names the directory itself; any other loop is noted.
            if child.name != "." {
                self.skip(&child_shown, "directory loop");
            }
            return Ok(());
        }
        if child.flags & FLAG_REPARSE != 0 {
            self.skip(&child_shown, "reparse point");
            return Ok(());
        }
        let record = match self.volume.read_record(index) {
            Ok(record) => record,
            Err(Error::Source) => return Err(Error::Source.into()),
            Err(e) => {
                self.skip(&child_shown, format!("record unreadable: {e}"));
                return Ok(());
            }
        };
        if child.reference.check_against(&record).is_err() {
            self.skip(&child_shown, "stale file reference");
            return Ok(());
        }
        if !record.in_use() {
            self.skip(&child_shown, "record not in use");
            return Ok(());
        }
        if has_reparse_attribute(&record)? {
            self.skip(&child_shown, "reparse point");
            return Ok(());
        }
        let mut name = sanitize(&child.name);
        let mut n = 0u32;
        while !used.insert(name.to_lowercase()) {
            n += 1;
            name = format!("{}~{n}", sanitize(&child.name));
        }
        let target = join_checked(dest, &name)?;
        if record.is_directory() {
            self.make_dir(&target)?;
            stack.push(dir_index);
            let result = self.walk(index, &target, &child_shown, stack);
            stack.pop();
            result
        } else {
            self.write_file(index, &target, &child_shown)
        }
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
        bytes: 0,
        visits: 0,
        skipped: Vec::new(),
        buf: vec![0u8; CHUNK],
    };
    let last = path_text
        .split(['\\', '/'])
        .rfind(|part| !part.is_empty() && *part != ".");
    let shown = format!("\\{}", path_text.trim_matches(['\\', '/']));
    match last {
        None => {
            // The root: its entries go straight into the output directory.
            run.walk(resolved.index, outdir, "\\", &mut Vec::new())?;
        }
        Some(part) => {
            let target = join_checked(outdir, &sanitize(part))?;
            if resolved.record.is_directory() {
                run.make_dir(&target)?;
                run.walk(resolved.index, &target, &shown, &mut Vec::new())?;
            } else {
                run.write_file(resolved.index, &target, &shown)?;
            }
        }
    }
    let Run {
        files,
        directories,
        bytes,
        skipped,
        ..
    } = run;
    // `files` counts directories too; report the two apart.
    let files = files - directories;
    if json {
        let items: Vec<String> = skipped
            .iter()
            .map(|(p, r)| Obj::new().str("path", p).str("reason", r).finish())
            .collect();
        let doc = Obj::new()
            .str("outdir", &outdir.to_string_lossy())
            .num("files", files)
            .num("directories", directories)
            .num("bytes", bytes)
            .raw("skipped", &json::array(&items))
            .finish();
        return emit(&format!("{doc}\n"));
    }
    for (p, r) in &skipped {
        eprintln!("ntfskit: skipped {p}: {r}");
    }
    emit(&format!(
        "extracted {files} files and {directories} directories ({bytes} bytes) to {}\n",
        outdir.display()
    ))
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
