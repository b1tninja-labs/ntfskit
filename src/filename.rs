//! The `$FILE_NAME` attribute body (row `ntfs.attr.filename`).
//!
//! Layout from `docs/sources.md` ("`$FILE_NAME`": LIBFSNTFS 6.4, FLATCAP `file_name.html`); one
//! real volume showed namespaces 0 to 3 ("Real-volume check"). The value is resident. Offsets:
//! 0 parent file reference (8),
//! 8 creation, 16 modification, 24 MFT change, 32 access (8 each), 40 allocated size (8), 48 real
//! size (8), 56 flags (4), 60 extended data: reparse tag or EA size (4), 64 name length in
//! characters (1), 65 namespace (1), 66 the UTF-16LE name, not terminated.
//!
//! Choices where the sources are silent:
//!
//! - A namespace byte outside 0 to 3 is carried as [`Namespace::Unknown`], not refused (the sources
//!   list only 0 to 3, and an unknown type is carried elsewhere in this crate).
//! - A name length of zero is accepted (FLATCAP's size range of 68 bytes and up suggests one
//!   character at least, but it is not stated as a rule).
//! - Bytes after the name are ignored.
//! - Timestamps, sizes and flags are raw; the time epoch and flag meanings are the caller's.

use crate::Error;
use crate::attr::Utf16Le;
use crate::le::{u8_at, u32_at, u64_at};

/// The fixed part, up to and including the namespace byte.
pub const FIXED_SIZE: usize = 66;

/// The namespace of a name (LIBFSNTFS 6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Namespace {
    /// 0, POSIX.
    Posix,
    /// 1, Windows.
    Win32,
    /// 2, DOS (8.3).
    Dos,
    /// 3, a name that is both DOS and Windows.
    Win32AndDos,
    /// Any other byte, carried.
    Unknown(u8),
}

impl Namespace {
    /// The namespace for its byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Posix,
            1 => Self::Win32,
            2 => Self::Dos,
            3 => Self::Win32AndDos,
            other => Self::Unknown(other),
        }
    }

    /// The byte of the namespace.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::Posix => 0,
            Self::Win32 => 1,
            Self::Dos => 2,
            Self::Win32AndDos => 3,
            Self::Unknown(byte) => byte,
        }
    }
}

/// A parsed `$FILE_NAME` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileName<'a> {
    /// The parent directory file reference, raw: the low 48 bits are the record index and the high
    /// 16 bits the sequence number (see [`FileName::parent_index`]).
    pub parent: u64,
    /// Creation time, raw (offset 8).
    pub created: u64,
    /// Modification time, raw (offset 16).
    pub modified: u64,
    /// MFT change time, raw (offset 24).
    pub mft_changed: u64,
    /// Access time, raw (offset 32).
    pub accessed: u64,
    /// Allocated size (offset 40).
    pub allocated: u64,
    /// Real size (offset 48).
    pub real: u64,
    /// Flags, raw (offset 56).
    pub flags: u32,
    /// Extended data, raw: a reparse tag or an EA size (offset 60).
    pub extended: u32,
    /// The namespace (offset 65).
    pub namespace: Namespace,
    /// The name, as stored.
    pub name: Utf16Le<'a>,
}

impl<'a> FileName<'a> {
    /// Parse the value of a `$FILE_NAME` attribute.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] when the value is shorter than the 66 fixed bytes;
    /// [`Error::Corrupt`] when the name length runs past the value.
    pub fn parse(value: &'a [u8]) -> Result<Self, Error> {
        let parent = u64_at(value, 0)?;
        let created = u64_at(value, 8)?;
        let modified = u64_at(value, 16)?;
        let mft_changed = u64_at(value, 24)?;
        let accessed = u64_at(value, 32)?;
        let allocated = u64_at(value, 40)?;
        let real = u64_at(value, 48)?;
        let flags = u32_at(value, 56)?;
        let extended = u32_at(value, 60)?;
        let name_len = usize::from(u8_at(value, 64)?);
        let namespace = Namespace::from_byte(u8_at(value, 65)?);
        let end = name_len
            .checked_mul(2)
            .and_then(|bytes| FIXED_SIZE.checked_add(bytes))
            .ok_or(Error::Corrupt("file name length"))?;
        let bytes = value
            .get(FIXED_SIZE..end)
            .ok_or(Error::Corrupt("file name past the value"))?;
        Ok(Self {
            parent,
            created,
            modified,
            mft_changed,
            accessed,
            allocated,
            real,
            flags,
            extended,
            namespace,
            name: Utf16Le::new(bytes),
        })
    }

    /// The record index of the parent: the low 48 bits of [`FileName::parent`].
    #[must_use]
    pub const fn parent_index(&self) -> u64 {
        self.parent & 0x0000_FFFF_FFFF_FFFF
    }

    /// The sequence number of the parent reference: the high 16 bits.
    #[must_use]
    pub fn parent_sequence(&self) -> u16 {
        u16::try_from(self.parent >> 48).unwrap_or(u16::MAX)
    }
}
