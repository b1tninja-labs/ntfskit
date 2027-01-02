//! `$UpCase` case folding and path resolution from the root directory (rows `ntfs.index.lookup`
//! and `ntfs.path.resolve`).
//!
//! # The `$UpCase` layout and its use: inferred, then agreed with one real volume
//!
//! `docs/sources.md` ("Second reading round", `$UpCase`) records that LIBFSNTFS gives **no layout**
//! and FLATCAP says only "a 128KB file full of capital letters" with `A` at offset 0x82. The
//! reading used here is an **inference, not a source statement**: 2-byte little-endian entries
//! indexed by UTF-16 code unit, 65,536 entries in 128 KiB, each entry the upper-case form.
//! [`UpCase::compare`] folds each unit and compares unit-wise, then by length. One real Windows
//! volume (512-byte sectors; `docs/sources.md`, "Real-volume check") agreed: that comparator
//! reproduced the on-disk order of a 4,352-entry directory. That is one volume, one Windows
//! version; the comparator can still disagree with the index order elsewhere, which is why
//! [`lookup`] falls back to a scan when the ordered descent ([`lookup_fast`]) misses. 4Kn sectors,
//! the VCN unit of index records smaller than a cluster and a resident compressed flag remain
//! unverified.
//!
//! # Choices where the sources are silent
//!
//! - A stream over [`MAX_UPCASE_BYTES`] (128 KiB) is [`Error::Limit`]; an odd or empty size is
//!   [`Error::Invalid`]; a missing `$DATA` is [`Error::Corrupt`]. A shorter table is accepted and a
//!   code unit without an entry maps to itself.
//! - [`UpCase::ascii`] and [`UpCase::identity`] are fallbacks for callers without the table.
//! - [`lookup`] is the ordered descent, then a full scan when the descent misses **or hits a
//!   DOS-only entry** (so a Win32 name for the same folded name wins). The scan is linear in the
//!   directory; the descent is logarithmic when the comparator agrees with the index.
//! - Among entries whose names fold equal, a non-DOS entry (namespaces 0, 1, 3 and unknown)
//!   whose UTF-16 units equal the requested name exactly is preferred (POSIX names can differ
//!   only in case), else the first non-DOS entry in tree order; a DOS-only entry (2) is returned
//!   only when nothing else matches. A
//!   DOS name alone matches a lookup, so `PROGRA~1` resolves to the same record as `Program Files`.
//! - [`resolve`] returns `Ok(None)` for a missing component ([`Error`] has no not-found kind). A
//!   component that is a file but is used as a directory is [`Error::Invalid`]
//!   (`"record is not a directory"`).
//! - Empty and `.` components are dropped; `..` is [`Error::Invalid`]; more than [`MAX_DEPTH`]
//!   components is [`Error::Limit`]. A path with no components resolves to the root.
//! - The root is record [`ROOT_RECORD`] (5; `docs/sources.md`, second reading round). Each entry's
//!   reference is checked against the target record's sequence number (stale is
//!   `Invalid("stale file reference")`), and the target must be in use.
//! - A reparse point is [`Error::Unsupported`]: file attribute bit 0x400 in the entry's
//!   `$FILE_NAME` flags, a `$REPARSE_POINT` (0xC0) attribute in the base record, or an entry of
//!   type 0xC0 in the base record's `$ATTRIBUTE_LIST` (the attribute lives in an extension record,
//!   which is not read). Checked on every component, the last included. When neither the flag nor
//!   the base record decides it, the list is read and walked whole, under the caps of
//!   [`Volume::stream_of`] (list value [`crate::volume::MAX_LIST_BYTES`], entries
//!   [`crate::attrlist::MAX_ENTRIES`]), and a malformed list is an error.

use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::Error;
use crate::attr::AttrType;
use crate::dir::{DirEntry, Directory};
use crate::filename::Namespace;
use crate::record::FileRecord;
use crate::source::ByteSource;
use crate::volume::Volume;

/// The root directory's MFT record number (`docs/sources.md`, second reading round; secondary).
pub const ROOT_RECORD: u64 = 5;
/// The `$UpCase` MFT record number (same source).
pub const UPCASE_RECORD: u64 = 10;
/// The most bytes of `$UpCase` read: 65,536 two-byte entries. A crate cap.
pub const MAX_UPCASE_BYTES: u64 = 1 << 17;
/// The most path components resolved. A crate cap, not a format rule.
pub const MAX_DEPTH: usize = 64;
/// The `$FILE_NAME` file attribute flag for a reparse point (0x400).
pub const FLAG_REPARSE: u32 = 0x0400;

/// A case-folding table. See the module documentation: the layout and its use are inferred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpCase {
    table: Vec<u16>,
    ascii: bool,
}

impl UpCase {
    /// No folding: every unit maps to itself.
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            table: Vec::new(),
            ascii: false,
        }
    }

    /// ASCII upper-casing only (`a` to `z`); every other unit maps to itself. A fallback for
    /// callers without `$UpCase`.
    #[must_use]
    pub const fn ascii() -> Self {
        Self {
            table: Vec::new(),
            ascii: true,
        }
    }

    /// Build from the bytes of `$UpCase`: 2-byte little-endian entries (inferred layout).
    ///
    /// # Errors
    ///
    /// [`Error::Limit`] over [`MAX_UPCASE_BYTES`]; [`Error::Invalid`] for an odd or zero length.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() as u64 > MAX_UPCASE_BYTES {
            return Err(Error::Limit("$UpCase size"));
        }
        if bytes.is_empty() || bytes.len() % 2 != 0 {
            return Err(Error::Invalid("$UpCase size"));
        }
        let table = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        Ok(Self {
            table,
            ascii: false,
        })
    }

    /// Read `$UpCase` (record [`UPCASE_RECORD`], unnamed `$DATA`) from `volume`.
    ///
    /// # Errors
    ///
    /// Record and stream errors; [`Error::Corrupt`] without a `$DATA`; as [`UpCase::from_bytes`]
    /// for the size, which is checked before anything is allocated.
    pub fn load<S: ByteSource>(volume: &Volume<S>) -> Result<Self, Error> {
        let stream = volume
            .stream_of(UPCASE_RECORD, AttrType::Data, "")?
            .ok_or(Error::Corrupt("$UpCase without a data stream"))?;
        let size = stream.size();
        if size > MAX_UPCASE_BYTES {
            return Err(Error::Limit("$UpCase size"));
        }
        let mut bytes =
            alloc::vec![0u8; usize::try_from(size).map_err(|_| Error::Limit("$UpCase"))?];
        stream.read_at(volume.source(), 0, &mut bytes)?;
        Self::from_bytes(&bytes)
    }

    /// The folded form of one code unit.
    #[must_use]
    pub fn fold(&self, unit: u16) -> u16 {
        if let Some(&mapped) = self.table.get(usize::from(unit)) {
            mapped
        } else if self.ascii && (0x61..=0x7A).contains(&unit) {
            unit - 0x20
        } else {
            unit
        }
    }

    /// Compare two names: each unit folded, compared unit by unit, then by length. It matched
    /// the on-disk order of one directory of one real volume (module documentation).
    #[must_use]
    pub fn compare(&self, a: &[u16], b: &[u16]) -> Ordering {
        a.iter()
            .map(|&u| self.fold(u))
            .cmp(b.iter().map(|&u| self.fold(u)))
    }

    /// Whether the two names are equal after folding.
    #[must_use]
    pub fn eq_folded(&self, a: &[u16], b: &[u16]) -> bool {
        a.len() == b.len() && self.compare(a, b) == Ordering::Equal
    }
}

/// Ordered-descent lookup of `name` in `directory` with [`UpCase::compare`]. Logarithmic, but it
/// can miss a name when the comparator disagrees with the index order, and it returns the first
/// folded match whatever its namespace.
///
/// # Errors
///
/// As [`Directory::lookup_with`].
pub fn lookup_fast<S: ByteSource>(
    directory: &Directory<'_, S>,
    upcase: &UpCase,
    name: &[u16],
) -> Result<Option<DirEntry>, Error> {
    directory.lookup_with(name, |a, b| upcase.compare(a, b))
}

/// Linear scan for `name` with [`UpCase::eq_folded`]. Among folded-equal entries a non-DOS entry
/// whose UTF-16 units equal `name` exactly wins, else the first non-DOS entry in tree order, else
/// the first DOS-only entry. Does not depend on the index order.
///
/// # Errors
///
/// Any error of the walk.
pub fn lookup_scan<S: ByteSource>(
    directory: &Directory<'_, S>,
    upcase: &UpCase,
    name: &[u16],
) -> Result<Option<DirEntry>, Error> {
    let mut dos = None;
    let mut folded = None;
    let mut units: Vec<u16> = Vec::new();
    for entry in directory.index()?.walk()? {
        let entry = entry?;
        let file_name = entry.file_name()?;
        units.clear();
        units.extend(file_name.name.units());
        if !upcase.eq_folded(name, &units) {
            continue;
        }
        if file_name.namespace == Namespace::Dos {
            if dos.is_none() {
                dos = Some(entry);
            }
        } else if units == name {
            return Ok(Some(entry));
        } else if folded.is_none() {
            folded = Some(entry);
        }
    }
    Ok(folded.or(dos))
}

/// Case-insensitive lookup: the ordered descent, then a scan when it misses, finds a DOS-only
/// entry or finds an entry whose name is not exactly `name` (POSIX names can differ only in case,
/// and the descent returns the first folded match, so an exact sibling may exist). Cost:
/// logarithmic when the hit is an exact non-DOS match, linear in the directory otherwise (every
/// miss and every case-different hit scans). The scan is what makes a wrong comparator harmless.
/// Among folded-equal entries the preference is that of [`lookup_scan`].
///
/// # Errors
///
/// Errors of the descent and of the scan.
pub fn lookup<S: ByteSource>(
    directory: &Directory<'_, S>,
    upcase: &UpCase,
    name: &[u16],
) -> Result<Option<DirEntry>, Error> {
    if let Some(entry) = lookup_fast(directory, upcase, name)? {
        let file_name = entry.file_name()?;
        if file_name.namespace != Namespace::Dos && file_name.name.units().eq(name.iter().copied())
        {
            return Ok(Some(entry));
        }
    }
    lookup_scan(directory, upcase, name)
}

/// A resolved path: the record number and the record itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// The MFT record number, for [`Volume::stream_of`].
    pub index: u64,
    /// The record.
    pub record: FileRecord,
}

/// Resolve `path` (components split on `\` and `/`) from the root directory; `Ok(None)` when a
/// component is missing. See the module documentation for every rule.
///
/// # Errors
///
/// [`Error::Invalid`] for `..`, a stale reference, a record not in use or a non-directory used as
/// one; [`Error::Limit`] past [`MAX_DEPTH`] components; [`Error::Unsupported`] for a reparse
/// point; record, index, attribute-list and stream errors ([`Error::Corrupt`] for a malformed
/// `$ATTRIBUTE_LIST` of a component, [`Error::Limit`] for one past the caps).
pub fn resolve<S: ByteSource>(
    volume: &Volume<S>,
    upcase: &UpCase,
    path: &str,
) -> Result<Option<Resolved>, Error> {
    let mut parts: Vec<Vec<u16>> = Vec::new();
    for part in path.split(['\\', '/']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(Error::Invalid("'..' in a path"));
        }
        if parts.len() == MAX_DEPTH {
            return Err(Error::Limit("path depth"));
        }
        parts.push(part.encode_utf16().collect());
    }
    let mut index = ROOT_RECORD;
    let mut record = volume.read_record(index)?;
    for part in &parts {
        let directory = Directory::open(volume, index)?;
        let Some(entry) = lookup(&directory, upcase, part)? else {
            return Ok(None);
        };
        let reference = entry.reference();
        let reparse_flag = entry.file_name()?.flags & FLAG_REPARSE != 0;
        index = reference.index();
        record = volume.read_record(index)?;
        reference.check_against(&record)?;
        if !record.in_use() {
            return Err(Error::Invalid("file record not in use"));
        }
        if reparse_flag || volume.has_attribute(&record, AttrType::ReparsePoint)? {
            return Err(Error::Unsupported("reparse point"));
        }
    }
    Ok(Some(Resolved { index, record }))
}

/// Resolve `path` and read its unnamed `$DATA` stream whole. `Ok(None)` for a missing component
/// or a file without a default stream.
///
/// # Errors
///
/// As [`resolve`]; [`Error::Limit`] when the stream's size exceeds `max_len`, checked before any
/// allocation.
pub fn read_file<S: ByteSource>(
    volume: &Volume<S>,
    upcase: &UpCase,
    path: &str,
    max_len: u64,
) -> Result<Option<Vec<u8>>, Error> {
    let Some(resolved) = resolve(volume, upcase, path)? else {
        return Ok(None);
    };
    let Some(stream) = volume.stream_of(resolved.index, AttrType::Data, "")? else {
        return Ok(None);
    };
    if stream.size() > max_len {
        return Err(Error::Limit("file size over the caller's cap"));
    }
    let mut bytes =
        alloc::vec![0u8; usize::try_from(stream.size()).map_err(|_| Error::Limit("file size"))?];
    stream.read_at(volume.source(), 0, &mut bytes)?;
    Ok(Some(bytes))
}
