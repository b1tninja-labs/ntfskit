//! `info`, `ls`, `stat` and `cat`, and the helpers `extract` shares with them.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Write as _;

use ntfskit::attr::AttrType;
use ntfskit::dir::Directory;
use ntfskit::filename::Namespace;
use ntfskit::path::{self, FLAG_REPARSE, UpCase};
use ntfskit::record::FileReference;
use ntfskit::volume::{MirrorState, Volume};
use ntfskit::{ByteSource, Error};

use crate::facts::{self, NameInfo, StreamInfo, Want};
use crate::json::{self, Obj};
use crate::text::escape;
use crate::{Failure, emit, filetime};

/// The chunk `cat` and `extract` read and write at a time.
pub const CHUNK: usize = 1 << 20;

pub fn load_upcase<S: ByteSource>(volume: &Volume<S>) -> UpCase {
    match UpCase::load(volume) {
        Ok(table) => table,
        Err(e) => {
            eprintln!("ntfskit: warning: $UpCase not loaded ({e}); folding ASCII case only");
            UpCase::ascii()
        }
    }
}

pub fn resolve_or_fail<S: ByteSource>(
    volume: &Volume<S>,
    upcase: &UpCase,
    path_text: &str,
) -> Result<path::Resolved, Failure> {
    path::resolve(volume, upcase, path_text)?
        .ok_or_else(|| Failure::bad(format!("no such file or directory: {path_text}")))
}

/// One named entry of a directory.
pub struct Child {
    pub reference: FileReference,
    pub name: String,
    /// The `$FILE_NAME` flags in the index key.
    pub flags: u32,
    /// The size in the index key (can be stale).
    pub key_real: u64,
}

/// The entries of a directory.
pub struct Listing {
    /// Those to show: a DOS (8.3) twin of a long name is left out.
    pub children: Vec<Child>,
    /// How many entries the index holds, the twins included.
    pub entries: u64,
}

/// A DOS-namespace entry is a twin when a non-DOS entry of the listing names the same file. One
/// without a twin is the only name of its file and stays.
fn drop_dos_twins(all: Vec<(Namespace, Child)>) -> Listing {
    let entries = all.len() as u64;
    let long: HashSet<FileReference> = all
        .iter()
        .filter(|(namespace, _)| *namespace != Namespace::Dos)
        .map(|(_, child)| child.reference)
        .collect();
    let children = all
        .into_iter()
        .filter(|(namespace, child)| {
            *namespace != Namespace::Dos || !long.contains(&child.reference)
        })
        .map(|(_, child)| child)
        .collect();
    Listing { children, entries }
}

pub fn children<S: ByteSource>(directory: &Directory<'_, S>) -> Result<Listing, Error> {
    let mut all = Vec::new();
    for entry in directory.list()? {
        let name = entry.file_name()?;
        all.push((
            name.namespace,
            Child {
                reference: entry.reference(),
                name: name.name.to_string_lossy(),
                flags: name.flags,
                key_real: name.real,
            },
        ));
    }
    Ok(drop_dos_twins(all))
}

const fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

#[allow(clippy::too_many_lines)] // two renderings of one set of facts
pub fn info<S: ByteSource>(volume: &Volume<S>, start: u64, json: bool) -> Result<(), Failure> {
    let boot = volume.boot();
    let mft_size = volume.mft().size();
    let records = mft_size / u64::from(boot.mft_record_size());
    let report = volume.mirror_report();
    let states = report.states();
    let same = states.iter().filter(|s| **s == MirrorState::Same).count() as u64;
    let differ = states
        .iter()
        .filter(|s| **s == MirrorState::Differs)
        .count() as u64;
    let unreadable = states
        .iter()
        .filter(|s| {
            matches!(
                s,
                MirrorState::MftUnreadable(_) | MirrorState::MirrorUnreadable(_)
            )
        })
        .count() as u64;
    let compared = states.len() as u64;
    let serial = format!("{:#018x}", boot.serial());
    let info = volume.volume_info();
    if json {
        let version = info
            .as_ref()
            .ok()
            .map(|v| format!("{}.{}", v.major, v.minor));
        let flags = match &info {
            Ok(v) => Obj::new()
                .num("bits", u64::from(v.flags.bits()))
                .bool("dirty", v.flags.dirty())
                .bool("chkdsk_underway", v.flags.chkdsk_underway())
                .bool("modified_by_chkdsk", v.flags.modified_by_chkdsk())
                .finish(),
            Err(_) => "null".to_owned(),
        };
        let doc = Obj::new()
            .num("volume_offset", start)
            .num("volume_size", boot.volume_size())
            .num("bytes_per_sector", u64::from(boot.bytes_per_sector()))
            .num("sectors_per_cluster", u64::from(boot.sectors_per_cluster()))
            .num("cluster_size", u64::from(boot.cluster_size()))
            .num("total_sectors", boot.total_sectors())
            .str("serial", &serial)
            .raw(
                "mft",
                &Obj::new()
                    .num("lcn", boot.mft_lcn())
                    .num("offset", boot.mft_offset())
                    .num("record_size", u64::from(boot.mft_record_size()))
                    .num("size", mft_size)
                    .num("records", records)
                    .finish(),
            )
            .raw(
                "mft_mirror",
                &Obj::new()
                    .num("lcn", boot.mft_mirror_lcn())
                    .num("offset", boot.mft_mirror_offset())
                    .finish(),
            )
            .num("index_record_size", u64::from(boot.index_record_size()))
            .opt_str("ntfs_version", version.as_deref())
            .raw("volume_flags", &flags)
            .opt_str(
                "volume_info_error",
                info.as_ref().err().map(ToString::to_string).as_deref(),
            )
            .raw(
                "mirror",
                &Obj::new()
                    .num("compared", compared)
                    .num("same", same)
                    .num("differ", differ)
                    .num("unreadable", unreadable)
                    .finish(),
            )
            .finish();
        return emit(&format!("{doc}\n"));
    }
    let mut text = String::new();
    let mut line = |s: String| {
        text.push_str(&s);
        text.push('\n');
    };
    line(format!("volume offset in image: {start}"));
    line(format!("volume size: {} bytes", boot.volume_size()));
    line(format!("bytes per sector: {}", boot.bytes_per_sector()));
    line(format!(
        "sectors per cluster: {}",
        boot.sectors_per_cluster()
    ));
    line(format!("cluster size: {} bytes", boot.cluster_size()));
    line(format!("total sectors: {}", boot.total_sectors()));
    line(format!("serial: {serial}"));
    line(format!(
        "mft: cluster {} (byte {}), record size {} bytes",
        boot.mft_lcn(),
        boot.mft_offset(),
        boot.mft_record_size()
    ));
    line(format!("mft size: {mft_size} bytes ({records} records)"));
    line(format!(
        "mft mirror: cluster {} (byte {})",
        boot.mft_mirror_lcn(),
        boot.mft_mirror_offset()
    ));
    line(format!(
        "index record size: {} bytes",
        boot.index_record_size()
    ));
    match &info {
        Ok(v) => {
            line(format!("ntfs version: {}.{}", v.major, v.minor));
            line(format!(
                "volume flags: {:#06x} (dirty: {}, chkdsk underway: {}, modified by chkdsk: {})",
                v.flags.bits(),
                yes_no(v.flags.dirty()),
                yes_no(v.flags.chkdsk_underway()),
                yes_no(v.flags.modified_by_chkdsk())
            ));
        }
        Err(e) => {
            line(format!("ntfs version: unavailable ({e})"));
            line(format!("volume flags: unavailable ({e})"));
        }
    }
    line(format!(
        "mirror: {compared} records compared, {same} same, {differ} differ, {unreadable} unreadable"
    ));
    emit(&text)
}

/// The kind (`d`, `f` or `?`) and the size of a child, from its own record.
fn describe<S: ByteSource>(volume: &Volume<S>, child: &Child) -> (char, u64) {
    let index = child.reference.index();
    match volume.read_record(index) {
        Ok(record) if record.is_directory() => ('d', 0),
        Ok(_) => (
            'f',
            match volume.stream_of(index, AttrType::Data, "") {
                Ok(Some(stream)) => stream.size(),
                _ => child.key_real,
            },
        ),
        Err(_) => ('?', child.key_real),
    }
}

pub fn ls<S: ByteSource>(volume: &Volume<S>, path_text: &str, json: bool) -> Result<(), Failure> {
    let upcase = load_upcase(volume);
    let resolved = resolve_or_fail(volume, &upcase, path_text)?;
    let directory = Directory::open(volume, resolved.index)?;
    let mut text = String::new();
    let mut items = Vec::new();
    for child in children(&directory)?.children {
        let index = child.reference.index();
        let (kind, size) = describe(volume, &child);
        if json {
            items.push(
                Obj::new()
                    .num("record", index)
                    .str(
                        "type",
                        match kind {
                            'd' => "dir",
                            'f' => "file",
                            _ => "unknown",
                        },
                    )
                    .num("size", size)
                    .str("name", &child.name)
                    .finish(),
            );
        } else {
            let _ = writeln!(text, "{index:>8} {kind} {size:>12} {}", escape(&child.name));
        }
    }
    if json {
        text = format!(
            "{}\n",
            Obj::new()
                .str("path", path_text)
                .raw("entries", &json::array(&items))
                .finish()
        );
    }
    emit(&text)
}

const fn namespace_name(ns: Namespace) -> &'static str {
    match ns {
        Namespace::Posix => "posix",
        Namespace::Win32 => "win32",
        Namespace::Dos => "dos",
        Namespace::Win32AndDos => "win32+dos",
        Namespace::Unknown(_) => "unknown",
    }
}

/// The real size of a `$DATA` stream, through the library's list-aware reader.
fn stream_size<S: ByteSource>(
    volume: &Volume<S>,
    index: u64,
    stream: &StreamInfo,
) -> Result<u64, Error> {
    if !stream.exact_name {
        return Err(Error::Unsupported("stream name is not valid UTF-16"));
    }
    volume
        .stream_of(index, AttrType::Data, &stream.name)?
        .map(|s| s.size())
        .ok_or(Error::Corrupt("stream vanished"))
}

/// `raw` and its ISO form (or why there is none) for the human output.
fn time_text(raw: u64) -> String {
    filetime::to_iso(raw).map_or_else(
        || format!("out of range (raw {raw})"),
        |iso| format!("{iso} (raw {raw})"),
    )
}

fn time_json(raw: u64) -> String {
    Obj::new()
        .num("raw", raw)
        .opt_str("iso", filetime::to_iso(raw).as_deref())
        .finish()
}

#[allow(clippy::too_many_lines)] // two renderings of one set of facts
pub fn stat<S: ByteSource>(volume: &Volume<S>, path_text: &str, json: bool) -> Result<(), Failure> {
    let upcase = load_upcase(volume);
    let resolved = resolve_or_fail(volume, &upcase, path_text)?;
    let (index, record) = (resolved.index, &resolved.record);
    let facts = facts::gather(volume, index, record, Want::All)?;
    let sizes: Vec<Result<u64, Error>> = facts
        .streams
        .iter()
        .map(|s| stream_size(volume, index, s))
        .collect();
    // The flags of the first name that is not a DOS twin (a record with only a DOS name uses it).
    let name_flags = facts
        .names
        .iter()
        .find(|n| n.namespace != Namespace::Dos)
        .or(facts.names.first())
        .map_or(0, |n| n.flags);
    let reparse = name_flags & FLAG_REPARSE != 0 || facts.reparse_attribute;
    let unnamed = facts.streams.iter().find(|s| s.name.is_empty());
    let size = facts
        .streams
        .iter()
        .zip(&sizes)
        .find(|(s, _)| s.name.is_empty())
        .and_then(|(_, size)| size.as_ref().ok().copied());
    let allocated = unnamed.and_then(|s| s.allocated);
    let any = |f: fn(&StreamInfo) -> bool| facts.streams.iter().any(f);
    let (compressed, sparse, encrypted) = (
        any(|s| s.compressed),
        any(|s| s.sparse),
        any(|s| s.encrypted),
    );
    let kind = if record.is_directory() { "dir" } else { "file" };
    // As in a listing, a DOS name is a twin only of a non-DOS name in the same directory.
    let long: HashSet<u64> = facts
        .names
        .iter()
        .filter(|n| n.namespace != Namespace::Dos)
        .map(|n| n.parent)
        .collect();
    let names: Vec<&NameInfo> = facts
        .names
        .iter()
        .filter(|n| n.namespace != Namespace::Dos || !long.contains(&n.parent))
        .collect();
    if json {
        let times = facts.times.as_ref().map_or_else(
            || "null".to_owned(),
            |t| {
                Obj::new()
                    .raw("created", &time_json(t.created))
                    .raw("modified", &time_json(t.altered))
                    .raw("mft_changed", &time_json(t.mft_changed))
                    .raw("accessed", &time_json(t.accessed))
                    .finish()
            },
        );
        let name_items: Vec<String> = names
            .iter()
            .map(|n| {
                Obj::new()
                    .num("parent", n.parent)
                    .str("namespace", namespace_name(n.namespace))
                    .str("name", &n.name)
                    .finish()
            })
            .collect();
        let stream_items: Vec<String> = facts
            .streams
            .iter()
            .zip(&sizes)
            .map(|(s, size)| {
                Obj::new()
                    .str("name", &s.name)
                    .bool("resident", s.resident)
                    .opt_num("size", size.as_ref().ok().copied())
                    .opt_num("allocated", s.allocated)
                    .bool("compressed", s.compressed)
                    .bool("sparse", s.sparse)
                    .bool("encrypted", s.encrypted)
                    .finish()
            })
            .collect();
        let doc = Obj::new()
            .str("path", path_text)
            .num("record", index)
            .num("sequence", u64::from(record.sequence()))
            .str("type", kind)
            .bool("in_use", record.in_use())
            .num("hard_link_count", u64::from(record.hard_link_count()))
            .opt_num("size", size)
            .opt_num("allocated", allocated)
            .raw(
                "flags",
                &Obj::new()
                    .num("name_flags", u64::from(name_flags))
                    .bool("reparse", reparse)
                    .bool("compressed", compressed)
                    .bool("sparse", sparse)
                    .bool("encrypted", encrypted)
                    .finish(),
            )
            .raw("times", &times)
            .raw("names", &json::array(&name_items))
            .raw("streams", &json::array(&stream_items))
            .finish();
        return emit(&format!("{doc}\n"));
    }
    let mut t = String::new();
    let _ = writeln!(t, "record: {index}");
    let _ = writeln!(t, "sequence: {}", record.sequence());
    let _ = writeln!(
        t,
        "type: {}",
        if kind == "dir" { "directory" } else { "file" }
    );
    let _ = writeln!(t, "in use: {}", yes_no(record.in_use()));
    let _ = writeln!(t, "hard link count: {}", record.hard_link_count());
    match size {
        Some(n) => {
            let _ = writeln!(t, "size: {n}");
        }
        None => t.push_str("size: none\n"),
    }
    match (allocated, unnamed) {
        (Some(n), _) => {
            let _ = writeln!(t, "allocated: {n}");
        }
        (None, Some(_)) => t.push_str("allocated: resident\n"),
        (None, None) => t.push_str("allocated: none\n"),
    }
    let _ = writeln!(
        t,
        "flags: name flags {name_flags:#010x}, reparse: {}, compressed: {}, sparse: {}, encrypted: {}",
        yes_no(reparse),
        yes_no(compressed),
        yes_no(sparse),
        yes_no(encrypted)
    );
    if let Some(times) = &facts.times {
        let _ = writeln!(t, "created: {}", time_text(times.created));
        let _ = writeln!(t, "modified: {}", time_text(times.altered));
        let _ = writeln!(t, "mft changed: {}", time_text(times.mft_changed));
        let _ = writeln!(t, "accessed: {}", time_text(times.accessed));
    } else {
        t.push_str("times: none ($STANDARD_INFORMATION not found)\n");
    }
    let _ = writeln!(t, "names: {}", names.len());
    for n in &names {
        let _ = writeln!(
            t,
            "  parent {} {} {}",
            n.parent,
            namespace_name(n.namespace),
            escape(&n.name)
        );
    }
    let _ = writeln!(t, "data streams: {}", facts.streams.len());
    for (s, size) in facts.streams.iter().zip(&sizes) {
        let label = if s.name.is_empty() {
            "(unnamed)".into()
        } else {
            escape(&s.name)
        };
        let size = size
            .as_ref()
            .map_or_else(|e| format!("unreadable ({e})"), ToString::to_string);
        let _ = writeln!(
            t,
            "  {label}: {size} bytes, {}{}{}{}{}",
            if s.resident {
                "resident"
            } else {
                "non-resident"
            },
            s.allocated
                .map_or_else(String::new, |a| format!(", allocated {a}")),
            if s.compressed { ", compressed" } else { "" },
            if s.sparse { ", sparse" } else { "" },
            if s.encrypted { ", encrypted" } else { "" },
        );
    }
    emit(&t)
}

pub fn cat<S: ByteSource>(
    volume: &Volume<S>,
    path_text: &str,
    stream_name: &str,
    max: u64,
) -> Result<(), Failure> {
    let upcase = load_upcase(volume);
    let resolved = resolve_or_fail(volume, &upcase, path_text)?;
    let stream = volume
        .stream_of(resolved.index, AttrType::Data, stream_name)?
        .ok_or_else(|| {
            if stream_name.is_empty() {
                Failure::bad(format!("{path_text} has no data stream"))
            } else {
                Failure::bad(format!(
                    "{path_text} has no data stream named {stream_name}"
                ))
            }
        })?;
    let size = stream.size();
    if size > max {
        return Err(Failure::bad(format!(
            "stream is {size} bytes, over the cap of {max}; pass --max {size} (or more) to read it"
        )));
    }
    let mut stdout = std::io::stdout().lock();
    let mut buf = vec![0u8; CHUNK.min(usize::try_from(size).unwrap_or(CHUNK))];
    let mut position = 0u64;
    while position < size {
        let n = buf
            .len()
            .min(usize::try_from(size - position).unwrap_or(usize::MAX));
        stream.read_at(volume.source(), position, &mut buf[..n])?;
        stdout
            .write_all(&buf[..n])
            .map_err(|e| Failure::io(format!("cannot write to stdout: {e}")))?;
        position += n as u64;
    }
    stdout
        .flush()
        .map_err(|e| Failure::io(format!("cannot write to stdout: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(namespace: Namespace, record: u64, name: &str) -> (Namespace, Child) {
        let child = Child {
            reference: FileReference::from_u64(record),
            name: name.to_owned(),
            flags: 0,
            key_real: 0,
        };
        (namespace, child)
    }

    #[test]
    fn a_dos_entry_is_dropped_only_with_a_twin_and_still_counted() {
        let listing = drop_dos_twins(vec![
            entry(Namespace::Win32, 1, "long name.txt"),
            entry(Namespace::Dos, 1, "LONGNA~1.TXT"),
            entry(Namespace::Dos, 2, "ONLY~1.TXT"),
        ]);
        let names: Vec<&str> = listing.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["long name.txt", "ONLY~1.TXT"]);
        assert_eq!(listing.entries, 3);
    }
}
