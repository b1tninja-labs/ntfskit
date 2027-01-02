//! record: the file record header and file references (rows `ntfs.record.header`,
//! `ntfs.record.reference`).
//!
//! Header layout (secondary, `docs/sources.md` "File record"; FLATCAP `file_record.html`,
//! LIBFSNTFS 5.1.1, 5.2): 0 signature (4), 4 update sequence offset (2), 6 update sequence count
//! (2), 8 `$LogFile` sequence number (8), 16 sequence (2), 18 hard link count (2), 20 first
//! attribute offset (2), 22 flags (2), 24 bytes in use (4), 28 bytes allocated (4), 32 base record
//! reference (8), 40 next attribute id (2). [`HEADER_LEN`] (42) bytes are read, through the last of
//! these fields; later fields (FC: 0x2C record number) are not. One real volume's records parsed
//! with this layout (`docs/sources.md`, "Real-volume check").
//!
//! File reference: low 48 bits MFT index, high 16 bits sequence. That is normative for the file
//! ID (MS-FSCC 2.1.9, 2.1.10); that the on-disk 8-byte reference has the same shape is S only.

use alloc::vec::Vec;

use crate::Error;
use crate::fixup;
use crate::le::{u16_at, u32_at, u64_at};

/// Bytes of the header this module reads (through the next attribute id at 40).
pub const HEADER_LEN: usize = 42;

/// Required alignment of the first attribute offset. **Choice:** the sources are silent; every
/// attribute and list entry they describe is 8-aligned, so the first attribute is required to be.
pub const FIRST_ATTRIBUTE_ALIGN: usize = 8;

/// Flag 0x0001: the record is in use (FC and LF agree).
pub const FLAG_IN_USE: u16 = 0x0001;

/// Flag 0x0002: the record is a directory (FC and LF agree).
pub const FLAG_DIRECTORY: u16 = 0x0002;

/// Flag 0x0004. FC calls it "extension", LF "in `$Extend`": the names conflict, so this crate
/// exposes only the bit.
pub const FLAG_BIT_0004: u16 = 0x0004;

/// Flag 0x0008. FC calls it "special index", LF "view index": the names conflict, so this crate
/// exposes only the bit.
pub const FLAG_BIT_0008: u16 = 0x0008;

const MASK_48: u64 = 0x0000_FFFF_FFFF_FFFF;

/// A file reference: a 48-bit MFT record index and a 16-bit sequence number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileReference {
    index: u64,
    sequence: u16,
}

impl FileReference {
    /// Build from parts.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when `index` does not fit in 48 bits.
    pub const fn new(index: u64, sequence: u16) -> Result<Self, Error> {
        if index > MASK_48 {
            return Err(Error::Invalid("file reference index"));
        }
        Ok(Self { index, sequence })
    }

    /// Split a 64-bit value: index in the low 48 bits, sequence in the high 16.
    #[must_use]
    pub const fn from_u64(raw: u64) -> Self {
        Self {
            index: raw & MASK_48,
            // The shift leaves exactly 16 bits.
            sequence: (raw >> 48) as u16,
        }
    }

    /// Split the 128-bit file ID form, whose high 64 bits MUST be zero (MS-FSCC 2.1.10).
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when any of the high 64 bits is set.
    pub fn from_u128(raw: u128) -> Result<Self, Error> {
        u64::try_from(raw)
            .map(Self::from_u64)
            .map_err(|_| Error::Invalid("128-bit file id high bits"))
    }

    /// The 64-bit form.
    #[must_use]
    pub const fn to_u64(self) -> u64 {
        self.index | ((self.sequence as u64) << 48)
    }

    /// The MFT record index.
    #[must_use]
    pub const fn index(self) -> u64 {
        self.index
    }

    /// The sequence number.
    #[must_use]
    pub const fn sequence(self) -> u16 {
        self.sequence
    }

    /// Whether this reference is stale against a target whose sequence number is `target`.
    #[must_use]
    pub const fn is_stale(self, target: u16) -> bool {
        self.sequence != target
    }

    /// Refuse the reference when its sequence differs from `record`'s: the record was reused.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when stale.
    pub const fn check_against(self, record: &FileRecord) -> Result<(), Error> {
        if self.is_stale(record.sequence) {
            Err(Error::Invalid("stale file reference"))
        } else {
            Ok(())
        }
    }
}

/// A parsed file record holding its own fixed-up copy of the bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRecord {
    bytes: Vec<u8>,
    lsn: u64,
    sequence: u16,
    hard_links: u16,
    first_attribute: usize,
    flags: u16,
    bytes_in_use: usize,
    base: FileReference,
    next_attribute_id: u16,
}

impl FileRecord {
    /// Parse the record in `raw`, whose length is the volume's record size.
    ///
    /// `raw` is never modified; the record keeps a copy with the update sequence fix-ups applied
    /// with `block_size` (see [`fixup`]). Accepted signature: `FILE`. `BAAD` is refused as
    /// [`Error::Corrupt`], anything else as [`Error::Invalid`]. Rules: bytes allocated equal to
    /// `raw.len()`, bytes in use at most bytes allocated, the first attribute offset at least
    /// [`HEADER_LEN`], a multiple of [`FIRST_ATTRIBUTE_ALIGN`] (choice) and below bytes in use.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] when `raw` is shorter than the header, [`Error::Invalid`] or
    /// [`Error::Corrupt`] as above, and any error of [`fixup::apply`].
    pub fn parse(raw: &[u8], block_size: usize) -> Result<Self, Error> {
        match raw.get(..4) {
            Some(b"FILE") => {}
            Some(b"BAAD") => return Err(Error::Corrupt("record marked BAAD")),
            Some(_) => return Err(Error::Invalid("file record signature")),
            None => return Err(Error::Truncated),
        }
        let usa_offset = usize::from(u16_at(raw, 4)?);
        let usa_count = usize::from(u16_at(raw, 6)?);
        let lsn = u64_at(raw, 8)?;
        let sequence = u16_at(raw, 16)?;
        let hard_links = u16_at(raw, 18)?;
        let first_attribute = usize::from(u16_at(raw, 20)?);
        let flags = u16_at(raw, 22)?;
        let bytes_in_use =
            usize::try_from(u32_at(raw, 24)?).map_err(|_| Error::Limit("bytes in use"))?;
        let bytes_allocated =
            usize::try_from(u32_at(raw, 28)?).map_err(|_| Error::Limit("bytes allocated"))?;
        let base = FileReference::from_u64(u64_at(raw, 32)?);
        let next_attribute_id = u16_at(raw, 40)?;

        if bytes_allocated != raw.len() {
            return Err(Error::Invalid(
                "bytes allocated differ from the record size",
            ));
        }
        if bytes_in_use > bytes_allocated {
            return Err(Error::Invalid("bytes in use exceed bytes allocated"));
        }
        if first_attribute < HEADER_LEN
            || first_attribute % FIRST_ATTRIBUTE_ALIGN != 0
            || first_attribute >= bytes_in_use
        {
            return Err(Error::Invalid("first attribute offset"));
        }

        let mut bytes = raw.to_vec();
        fixup::apply(&mut bytes, usa_offset, usa_count, block_size)?;
        Ok(Self {
            bytes,
            lsn,
            sequence,
            hard_links,
            first_attribute,
            flags,
            bytes_in_use,
            base,
            next_attribute_id,
        })
    }

    /// The whole record, fix-ups applied.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The bytes from the first attribute offset to bytes in use, for the attribute walker.
    #[must_use]
    pub fn attributes_region(&self) -> &[u8] {
        // Both bounds were checked in `parse`; `get` keeps this panic-free regardless.
        self.bytes
            .get(self.first_attribute..self.bytes_in_use)
            .unwrap_or(&[])
    }

    /// The `$LogFile` sequence number at offset 8.
    #[must_use]
    pub const fn lsn(&self) -> u64 {
        self.lsn
    }

    /// The record's sequence number.
    #[must_use]
    pub const fn sequence(&self) -> u16 {
        self.sequence
    }

    /// The hard link count.
    #[must_use]
    pub const fn hard_link_count(&self) -> u16 {
        self.hard_links
    }

    /// The offset of the first attribute.
    #[must_use]
    pub const fn first_attribute_offset(&self) -> usize {
        self.first_attribute
    }

    /// The raw flags word, including bits this crate does not name.
    #[must_use]
    pub const fn flags(&self) -> u16 {
        self.flags
    }

    /// Whether [`FLAG_IN_USE`] is set.
    #[must_use]
    pub const fn in_use(&self) -> bool {
        self.flags & FLAG_IN_USE != 0
    }

    /// Whether [`FLAG_DIRECTORY`] is set.
    #[must_use]
    pub const fn is_directory(&self) -> bool {
        self.flags & FLAG_DIRECTORY != 0
    }

    /// Whether the bit [`FLAG_BIT_0004`] is set (name disputed between the sources).
    #[must_use]
    pub const fn flag_0004(&self) -> bool {
        self.flags & FLAG_BIT_0004 != 0
    }

    /// Whether the bit [`FLAG_BIT_0008`] is set (name disputed between the sources).
    #[must_use]
    pub const fn flag_0008(&self) -> bool {
        self.flags & FLAG_BIT_0008 != 0
    }

    /// Bytes in use.
    #[must_use]
    pub const fn bytes_in_use(&self) -> usize {
        self.bytes_in_use
    }

    /// Bytes allocated (equal to the record length).
    #[must_use]
    pub fn bytes_allocated(&self) -> usize {
        self.bytes.len()
    }

    /// The base record reference; zero for a base record itself.
    #[must_use]
    pub const fn base_reference(&self) -> FileReference {
        self.base
    }

    /// The next attribute id.
    #[must_use]
    pub const fn next_attribute_id(&self) -> u16 {
        self.next_attribute_id
    }
}
