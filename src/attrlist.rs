//! attrlist: the `$ATTRIBUTE_LIST` attribute (row `ntfs.attrlist`).
//!
//! Layout (secondary, `docs/sources.md` "`$ATTRIBUTE_LIST`"; FLATCAP `attribute_list.html`,
//! LIBFSNTFS 6.3), entries 8-byte aligned: 0 type (4), 4 record length (2), 6 name length in
//! characters (1), 7 name offset (1), 8 starting VCN (8), 16 base file reference (8), 24 attribute
//! id (2), 26 name (UTF-16LE). Lists on one real volume read with this layout (`docs/sources.md`,
//! "Real-volume check").
//!
//! [`walk`] iterates the entries of a list value (the bytes of the resident value, or the content
//! of the non-resident stream). Rules, all bounds checks on top of the layout:
//!
//! - an entry is at least [`MIN_ENTRY_LEN`] (26) bytes, a multiple of 8, and lies inside the value;
//! - a non-empty name starts at or after offset 26 and ends inside the entry (**choice**: the
//!   sources only say the name follows the fixed part);
//! - at most [`MAX_ENTRIES`] entries (**choice**, a crate cap); more is [`Error::Limit`];
//! - bytes left over that cannot hold an entry are [`Error::Corrupt`] (the value is expected to
//!   be exactly its entries);
//! - an error is yielded once and ends the walk, so the walk always terminates.
//!
//! The reference of an entry is exposed as a [`FileReference`]. Following the entries to their
//! records is done by `Volume::stream_of` in the `volume` module.

use crate::Error;
use crate::attr::{AttrType, Utf16Le};
use crate::le::{u8_at, u16_at, u32_at, u64_at};
use crate::record::FileReference;

/// Bytes of the fixed part of an entry; the name starts here at the earliest.
pub const MIN_ENTRY_LEN: usize = 26;

/// Most entries accepted in one list (a crate cap, not a format rule).
pub const MAX_ENTRIES: usize = 1024;

/// One entry of an attribute list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListEntry<'a> {
    type_code: u32,
    length: u16,
    name: Utf16Le<'a>,
    starting_vcn: u64,
    reference: FileReference,
    id: u16,
}

impl<'a> ListEntry<'a> {
    /// The raw type code of the attribute the entry describes.
    #[must_use]
    pub const fn type_code(&self) -> u32 {
        self.type_code
    }

    /// The type, with [`AttrType::Unknown`] for a code that is not listed.
    #[must_use]
    pub const fn attr_type(&self) -> AttrType {
        AttrType::from_code(self.type_code)
    }

    /// The length of the entry in bytes (offset 4).
    #[must_use]
    pub const fn length(&self) -> u16 {
        self.length
    }

    /// The attribute name (empty for an unnamed attribute).
    #[must_use]
    pub const fn name(&self) -> Utf16Le<'a> {
        self.name
    }

    /// The first VCN the attribute (extent) covers (offset 8); 0 for a resident attribute.
    #[must_use]
    pub const fn starting_vcn(&self) -> u64 {
        self.starting_vcn
    }

    /// The reference of the MFT record that holds the attribute (offset 16).
    #[must_use]
    pub const fn reference(&self) -> FileReference {
        self.reference
    }

    /// The attribute id inside that record (offset 24).
    #[must_use]
    pub const fn id(&self) -> u16 {
        self.id
    }
}

/// Walk the entries of an attribute list value. See the module documentation for the rules.
#[must_use]
pub const fn walk(value: &[u8]) -> Entries<'_> {
    Entries {
        rest: value,
        count: 0,
        done: false,
    }
}

/// The iterator returned by [`walk`].
#[derive(Clone, Debug)]
pub struct Entries<'a> {
    rest: &'a [u8],
    count: usize,
    done: bool,
}

impl<'a> Entries<'a> {
    // The `Option` is the iterator item type; every call site returns it directly.
    #[allow(clippy::unnecessary_wraps)]
    fn fail(&mut self, error: Error) -> Option<Result<ListEntry<'a>, Error>> {
        self.done = true;
        Some(Err(error))
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = Result<ListEntry<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        if self.rest.is_empty() {
            self.done = true;
            return None;
        }
        if self.count >= MAX_ENTRIES {
            return self.fail(Error::Limit("attribute list entries"));
        }
        match split_entry(self.rest) {
            Ok((entry, rest)) => {
                self.rest = rest;
                self.count += 1;
                Some(Ok(entry))
            }
            Err(error) => self.fail(error),
        }
    }
}

/// Parse the entry at the start of `rest` and return it with the bytes after it.
fn split_entry(rest: &[u8]) -> Result<(ListEntry<'_>, &[u8]), Error> {
    if rest.len() < MIN_ENTRY_LEN {
        return Err(Error::Corrupt("attribute list entry past the value"));
    }
    let length = u16_at(rest, 4)?;
    let len = usize::from(length);
    if len < MIN_ENTRY_LEN {
        return Err(Error::Corrupt(
            "attribute list entry shorter than its header",
        ));
    }
    if len % 8 != 0 {
        return Err(Error::Corrupt(
            "attribute list entry length not a multiple of 8",
        ));
    }
    let (Some(raw), Some(after)) = (rest.get(..len), rest.get(len..)) else {
        return Err(Error::Corrupt("attribute list entry runs past the value"));
    };
    let name_len = usize::from(u8_at(raw, 6)?);
    let name_off = usize::from(u8_at(raw, 7)?);
    let name = if name_len == 0 {
        Utf16Le::new(&[])
    } else {
        if name_off < MIN_ENTRY_LEN {
            return Err(Error::Corrupt("attribute list name inside the header"));
        }
        let end = name_off + name_len * 2;
        Utf16Le::new(
            raw.get(name_off..end)
                .ok_or(Error::Corrupt("attribute list name past the entry"))?,
        )
    };
    let entry = ListEntry {
        type_code: u32_at(raw, 0)?,
        length,
        name,
        starting_vcn: u64_at(raw, 8)?,
        reference: FileReference::from_u64(u64_at(raw, 16)?),
        id: u16_at(raw, 24)?,
    };
    Ok((entry, after))
}
