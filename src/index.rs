//! Index root, index records and index entries (rows `ntfs.index.root`, `ntfs.index.alloc`,
//! `ntfs.index.entry`).
//!
//! Layout from `docs/sources.md`, "Index structures" (LIBFSNTFS 8.2 to 8.4, FLATCAP `index_root`,
//! `index_record`, `index_entry`, `node_header`). **No normative specification exists.** One real
//! volume (512-byte sectors) agreed with what it touched (`docs/sources.md`, "Real-volume check").
//!
//! Everything here works on slices that are **already fixed-up**: this module never applies the
//! update sequence array. [`IndexRecordHeader`] reports the raw update sequence offset and count so
//! the caller can pass them to the fix-up module before calling [`IndexRecordHeader::entries`].
//!
//! # Width rule
//!
//! The two secondary sources disagree on the width of the clusters-per-record field, the node flags
//! and the entry flags (1 byte followed by padding, or 4 bytes). This module reads the full 4-byte
//! little-endian word in every case and uses only the documented low bits (node flag `0x1`, entry
//! flags `0x1` and `0x2`; the clusters-per-record value is the low byte); the other bytes are
//! padding in one source and meaningful in neither, so they are ignored and never reported.
//!
//! # Offsets
//!
//! Offsets in a node header (first entry, total size, allocated size) are taken as relative to the
//! start of the node header (LIBFSNTFS). The layout notes in `docs/sources.md` ("Index
//! structures") do not state the base; the root directory of one real volume showed this one
//! ("Real-volume check"). In a root the node header starts
//! at byte 16 of the value; in an `INDX` record at byte 24.
//!
//! # Hostile input
//!
//! Every offset and length is checked against the buffer before use. A bad entry yields one
//! [`Error`] from the iterator and the iterator then ends; a node may hold at most
//! [`MAX_ENTRIES_PER_NODE`] entries.

use crate::Error;
use crate::le::{array_at, u8_at, u16_at, u32_at, u64_at};

/// The signature of an index record: the text `INDX`.
pub const SIGNATURE: [u8; 4] = *b"INDX";

/// Size of the fixed part of `$INDEX_ROOT` before the node header.
pub const ROOT_HEADER_SIZE: usize = 16;

/// Size of the fixed part of an index record before the node header.
pub const RECORD_HEADER_SIZE: usize = 24;

/// Size of a node header.
pub const NODE_HEADER_SIZE: usize = 16;

/// Size of the fixed part of an entry (before the key).
pub const ENTRY_HEADER_SIZE: usize = 16;

/// Entry flag: the entry has a sub-node VCN in its last 8 bytes.
pub const ENTRY_SUB_NODE: u32 = 0x1;

/// Entry flag: the entry is the last of its node and has no key.
pub const ENTRY_LAST: u32 = 0x2;

/// Node flag: the node is a branch (has children).
pub const NODE_BRANCH: u32 = 0x1;

/// The indexed attribute type of a directory index (`$FILE_NAME`).
pub const INDEXED_TYPE_FILE_NAME: u32 = 0x30;

/// Most entries one node may hold; this crate's cap, not the format's. A node of 64 KiB holds at
/// most 4,096 sixteen-byte entries, so the cap is generous.
pub const MAX_ENTRIES_PER_NODE: usize = 8192;

/// The collation rule of an index (LIBFSNTFS 8.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Collation {
    /// 0: binary.
    Binary,
    /// 1: Unicode, case-insensitive file name.
    Filename,
    /// 2: Unicode.
    Unicode,
    /// 0x10: unsigned 32-bit integer.
    U32,
    /// 0x11: security identifier.
    Sid,
    /// 0x12: security hash, then identifier.
    SecurityHash,
    /// 0x13: array of unsigned 32-bit integers.
    U32Array,
    /// A value no source lists.
    Unknown(u32),
}

impl Collation {
    /// Decodes a raw collation rule.
    #[must_use]
    pub const fn from_u32(raw: u32) -> Self {
        match raw {
            0x00 => Self::Binary,
            0x01 => Self::Filename,
            0x02 => Self::Unicode,
            0x10 => Self::U32,
            0x11 => Self::Sid,
            0x12 => Self::SecurityHash,
            0x13 => Self::U32Array,
            other => Self::Unknown(other),
        }
    }

    /// The raw value.
    #[must_use]
    pub const fn to_u32(self) -> u32 {
        match self {
            Self::Binary => 0x00,
            Self::Filename => 0x01,
            Self::Unicode => 0x02,
            Self::U32 => 0x10,
            Self::Sid => 0x11,
            Self::SecurityHash => 0x12,
            Self::U32Array => 0x13,
            Self::Unknown(raw) => raw,
        }
    }

    /// Whether a source lists this rule.
    #[must_use]
    pub const fn is_known(self) -> bool {
        !matches!(self, Self::Unknown(_))
    }

    /// Refuses a rule no source lists.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for [`Collation::Unknown`].
    pub const fn require_known(self) -> Result<Self, Error> {
        match self {
            Self::Unknown(_) => Err(Error::Unsupported("index collation rule")),
            known => Ok(known),
        }
    }
}

/// A node header (`node_header`): where the entries of a node are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeHeader {
    /// Byte offset of the node header within the buffer it was parsed from.
    pub start: usize,
    /// Offset of the first entry, relative to `start`.
    pub first_entry_offset: u32,
    /// Total size of the entries, relative to `start` (the end of the last entry).
    pub total_size: u32,
    /// Allocated size of the node, relative to `start`.
    pub allocated_size: u32,
    /// The flags word masked to the documented bits ([`NODE_BRANCH`]).
    pub flags: u32,
}

impl NodeHeader {
    /// Parses the 16-byte node header at `start` in `buf` and checks its offsets.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] when the header or the node it describes is outside `buf`;
    /// [`Error::Corrupt`] when the first entry lies inside the header or past the total size, or
    /// the total size exceeds the allocated size.
    pub fn parse(buf: &[u8], start: usize) -> Result<Self, Error> {
        let first_entry_offset = u32_at(buf, start)?;
        let total_size = u32_at(buf, offset(start, 4)?)?;
        let allocated_size = u32_at(buf, offset(start, 8)?)?;
        let flags = u32_at(buf, offset(start, 12)?)? & NODE_BRANCH;
        if (first_entry_offset as usize) < NODE_HEADER_SIZE {
            return Err(Error::Corrupt("node first entry inside the header"));
        }
        if first_entry_offset > total_size {
            return Err(Error::Corrupt("node first entry past the total size"));
        }
        if total_size > allocated_size {
            return Err(Error::Corrupt("node total size past the allocated size"));
        }
        let end = offset(start, total_size as usize)?;
        if end > buf.len() {
            return Err(Error::Truncated);
        }
        Ok(Self {
            start,
            first_entry_offset,
            total_size,
            allocated_size,
            flags,
        })
    }

    /// Whether the branch flag is set.
    #[must_use]
    pub const fn is_branch(&self) -> bool {
        self.flags & NODE_BRANCH != 0
    }

    /// The entries of this node in `buf`, which must be the buffer the header was parsed from.
    ///
    /// A range that does not fit `buf` yields one error from the iterator.
    #[must_use]
    pub fn entries<'a>(&self, buf: &'a [u8]) -> Entries<'a> {
        let range = offset(self.start, self.first_entry_offset as usize)
            .and_then(|first| Ok((first, offset(self.start, self.total_size as usize)?)));
        match range {
            Ok((first, end)) if end <= buf.len() => Entries {
                node: buf.get(..end).unwrap_or(&[]),
                pos: first,
                count: 0,
                done: false,
            },
            _ => Entries {
                node: &[],
                pos: 0,
                count: 0,
                done: false,
            },
        }
    }
}

/// The `$INDEX_ROOT` attribute value (`index_root`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexRoot<'a> {
    value: &'a [u8],
    /// The attribute type the index is over (0x30 for a directory).
    pub indexed_type: u32,
    /// The raw collation rule.
    pub collation_raw: u32,
    /// Bytes per index record.
    pub index_record_size: u32,
    /// The low byte of the clusters-per-record word, raw (same encoding as the boot sector's size
    /// byte; interpreting it is the caller's job). The other three bytes are ignored.
    pub clusters_per_record_raw: u8,
    /// The root's node header.
    pub node: NodeHeader,
}

impl<'a> IndexRoot<'a> {
    /// Parses a resident `$INDEX_ROOT` value.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] or [`Error::Corrupt`] as [`NodeHeader::parse`]; an unknown collation or
    /// indexed type is **not** an error here (see [`IndexRoot::require_file_name_index`]).
    pub fn parse(value: &'a [u8]) -> Result<Self, Error> {
        let indexed_type = u32_at(value, 0)?;
        let collation_raw = u32_at(value, 4)?;
        let index_record_size = u32_at(value, 8)?;
        // The whole word is read (width rule); bytes 13..16 are never used.
        let clusters_per_record_raw = u8_at(value, 12)?;
        u32_at(value, 12)?;
        let node = NodeHeader::parse(value, ROOT_HEADER_SIZE)?;
        Ok(Self {
            value,
            indexed_type,
            collation_raw,
            index_record_size,
            clusters_per_record_raw,
            node,
        })
    }

    /// The decoded collation rule.
    #[must_use]
    pub const fn collation(&self) -> Collation {
        Collation::from_u32(self.collation_raw)
    }

    /// Refuses everything but the directory index (`$FILE_NAME` keys, file-name collation).
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for another indexed type or any other collation, unknown ones
    /// included.
    pub const fn require_file_name_index(&self) -> Result<(), Error> {
        if self.indexed_type != INDEXED_TYPE_FILE_NAME {
            return Err(Error::Unsupported("indexed attribute type"));
        }
        match self.collation() {
            Collation::Filename => Ok(()),
            Collation::Unknown(_) => Err(Error::Unsupported("index collation rule")),
            _ => Err(Error::Unsupported("directory index collation")),
        }
    }

    /// The entries of the root node.
    #[must_use]
    pub fn entries(&self) -> Entries<'a> {
        self.node.entries(self.value)
    }
}

/// The header of an index record (`index_record`): `INDX`, the update sequence, LSN, VCN and the
/// node header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexRecordHeader {
    /// Offset of the update sequence array, for the fix-up module.
    pub usa_offset: u16,
    /// Number of update sequence words (including the check value), for the fix-up module.
    pub usa_count: u16,
    /// The log sequence number.
    pub lsn: u64,
    /// The virtual cluster number the record claims to sit at.
    pub vcn: u64,
    /// The node header (at byte 24).
    pub node: NodeHeader,
}

impl IndexRecordHeader {
    /// Parses a fixed-up index record.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] when `buf` is shorter than the header or the node;
    /// [`Error::Invalid`] when the signature is not `INDX`; [`Error::Corrupt`] as
    /// [`NodeHeader::parse`].
    pub fn parse(buf: &[u8]) -> Result<Self, Error> {
        let signature: [u8; 4] = array_at(buf, 0)?;
        if signature != SIGNATURE {
            return Err(Error::Invalid("index record signature"));
        }
        Ok(Self {
            usa_offset: u16_at(buf, 4)?,
            usa_count: u16_at(buf, 6)?,
            lsn: u64_at(buf, 8)?,
            vcn: u64_at(buf, 16)?,
            node: NodeHeader::parse(buf, RECORD_HEADER_SIZE)?,
        })
    }

    /// Checks the record's VCN against the position it was read from.
    ///
    /// # Errors
    ///
    /// [`Error::Corrupt`] when they differ.
    pub const fn check_vcn(&self, expected: u64) -> Result<(), Error> {
        if self.vcn == expected {
            Ok(())
        } else {
            Err(Error::Corrupt("index record VCN"))
        }
    }

    /// The entries of the record's node; `buf` is the buffer passed to [`Self::parse`].
    #[must_use]
    pub fn entries<'a>(&self, buf: &'a [u8]) -> Entries<'a> {
        self.node.entries(buf)
    }
}

/// One index entry (`index_entry`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexEntry<'a> {
    /// The raw 8-byte file reference (decoding is the record module's job).
    pub file_reference: u64,
    /// The entry length in bytes: at least 16, a multiple of 8, within the node.
    pub length: u16,
    /// The key length as stored (not used for the last entry, which has no key).
    pub key_length: u16,
    /// The flags word masked to the documented bits ([`ENTRY_SUB_NODE`], [`ENTRY_LAST`]).
    pub flags: u32,
    /// The key (for `$I30` a `$FILE_NAME` body); `None` for the last entry.
    pub key: Option<&'a [u8]>,
    /// The sub-node VCN from the last 8 bytes, when [`ENTRY_SUB_NODE`] is set.
    pub sub_node_vcn: Option<u64>,
}

impl IndexEntry<'_> {
    /// Whether this is the last entry of its node.
    #[must_use]
    pub const fn is_last(&self) -> bool {
        self.flags & ENTRY_LAST != 0
    }

    /// Whether the entry points to a sub-node.
    #[must_use]
    pub const fn has_sub_node(&self) -> bool {
        self.flags & ENTRY_SUB_NODE != 0
    }
}

/// Iterator over the entries of one node.
///
/// Yields `Err` once for a malformed entry or a walk that runs out of node without a last entry,
/// then ends. It ends after the last entry, and after [`MAX_ENTRIES_PER_NODE`] entries with
/// [`Error::Limit`].
#[derive(Clone, Debug)]
pub struct Entries<'a> {
    /// The buffer up to the end of the node's entries; empty when the node did not fit.
    node: &'a [u8],
    pos: usize,
    count: usize,
    done: bool,
}

impl<'a> Entries<'a> {
    fn fail(&mut self, error: Error) -> Result<IndexEntry<'a>, Error> {
        self.done = true;
        Err(error)
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = Result<IndexEntry<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        if self.node.is_empty() {
            return Some(self.fail(Error::Truncated));
        }
        if self.count >= MAX_ENTRIES_PER_NODE {
            return Some(self.fail(Error::Limit("entries per index node")));
        }
        let remaining = self.node.len().saturating_sub(self.pos);
        if remaining == 0 {
            return Some(self.fail(Error::Corrupt("index node without a last entry")));
        }
        match parse_entry(self.node, self.pos, remaining) {
            Ok(entry) => {
                self.count += 1;
                if entry.is_last() {
                    self.done = true;
                } else {
                    // length <= remaining was checked, so this stays within the node.
                    self.pos = self.pos.saturating_add(usize::from(entry.length));
                }
                Some(Ok(entry))
            }
            Err(error) => Some(self.fail(error)),
        }
    }
}

fn parse_entry(node: &[u8], pos: usize, remaining: usize) -> Result<IndexEntry<'_>, Error> {
    let file_reference = u64_at(node, pos)?;
    let length = u16_at(node, offset(pos, 8)?)?;
    let key_length = u16_at(node, offset(pos, 10)?)?;
    let flags = u32_at(node, offset(pos, 12)?)? & (ENTRY_SUB_NODE | ENTRY_LAST);
    let len = usize::from(length);
    if len < ENTRY_HEADER_SIZE || len % 8 != 0 {
        return Err(Error::Corrupt("index entry length"));
    }
    if len > remaining {
        return Err(Error::Corrupt("index entry past the node"));
    }
    let entry_end = offset(pos, len)?;
    let has_sub_node = flags & ENTRY_SUB_NODE != 0;
    let is_last = flags & ENTRY_LAST != 0;
    // The sub-node VCN occupies the last 8 bytes; the key must stop before it.
    let key_limit = if has_sub_node { len - 8 } else { len };
    if key_limit < ENTRY_HEADER_SIZE {
        return Err(Error::Corrupt("index entry too short for a sub-node"));
    }
    let key = if is_last {
        None
    } else {
        let key_end = ENTRY_HEADER_SIZE + usize::from(key_length);
        if key_end > key_limit {
            return Err(Error::Corrupt("index key past the entry"));
        }
        let from = offset(pos, ENTRY_HEADER_SIZE)?;
        let to = offset(pos, key_end)?;
        Some(node.get(from..to).ok_or(Error::Truncated)?)
    };
    let sub_node_vcn = if has_sub_node {
        Some(u64_at(node, entry_end - 8)?)
    } else {
        None
    };
    Ok(IndexEntry {
        file_reference,
        length,
        key_length,
        flags,
        key,
        sub_node_vcn,
    })
}

fn offset(base: usize, add: usize) -> Result<usize, Error> {
    base.checked_add(add).ok_or(Error::Truncated)
}
