//! Attribute headers: the walk over a record's attributes, the type codes, the resident and
//! non-resident forms and the flags (rows `ntfs.attr.header`, `ntfs.attr.types`,
//! `ntfs.attr.resident`, `ntfs.attr.nonresident`, `ntfs.attr.flags`).
//!
//! Every layout is from the secondary documents in `docs/sources.md` ("Attribute header" and
//! "Attribute type codes": LIBFSNTFS 5.5.1 to 5.5.3 and 6.1, FLATCAP `attribute_header.html`); one
//! real volume agreed with what it touched (`docs/sources.md`, "Real-volume check"). All offsets
//! inside an attribute are relative to the attribute's own start.
//!
//! [`walk`] runs over the attributes region of a record that has already been fixed up (the bytes
//! from the first-attribute offset to the bytes-in-use limit). The framing of the walk (type,
//! length) is checked before anything is read from an attribute; a framing error is yielded once
//! and ends the iteration, so the walk always terminates. An error inside one attribute (a value
//! outside it, a bad size order) is yielded for that attribute and the walk goes on, because the
//! length of the attribute is known.
//!
//! Choices where the sources are silent, all unverified:
//!
//! - A region that runs out without the `0xFFFFFFFF` end marker is [`Error::Corrupt`].
//! - The name offset must not point into the fixed header of its form (24 bytes resident, 64
//!   non-resident); the sources do not say.
//! - The resident value offset must not point into the fixed 24-byte header.
//! - The run list offset must lie in `64..=length`; an empty run list slice is accepted here and
//!   left to the run decoder.
//! - The compression unit is carried raw (the sources give its meaning only as unverified).
//! - The flags are carried as they are in both forms. A resident attribute with the compressed
//!   (`0x0001`) or sparse (`0x8000`) flag is **accepted**: FLATCAP says only a non-resident `$DATA`
//!   can be compressed, but nothing recorded verifies how Windows writes small files in a
//!   compressed directory (a resident `$DATA` header carrying the flag is recalled, unconfirmed), so
//!   refusing it would turn an unconfirmed guess into a refusal to read a real file.
//!   `Stream::from_attribute` reads a resident value whatever the flags say; a resident value is
//!   never decompressed.

use alloc::string::String;

use crate::Error;
use crate::le::{u8_at, u16_at, u32_at, u64_at};

/// The type code that ends an attribute list (LIBFSNTFS section 7 table, `docs/sources.md`).
pub const END_MARKER: u32 = 0xFFFF_FFFF;

/// The size of the common attribute header (LIBFSNTFS 5.5.1).
pub const COMMON_HEADER_SIZE: usize = 16;

/// The size of the resident header, common part included (offsets 16 to 23).
pub const RESIDENT_HEADER_SIZE: usize = 24;

/// The size of the non-resident header up to the initialized size, common part included. The
/// total allocated size at 64 comes on top of this only when the compression unit is non-zero.
pub const NONRESIDENT_HEADER_SIZE: usize = 64;

/// A record holds at most this many attributes before the walk gives up with [`Error::Limit`].
///
/// An attribute is at least 24 bytes, so a 4,096-byte record cannot hold more than 170; the cap is
/// far above that and only keeps a hostile region from sizing the walk.
pub const MAX_ATTRIBUTES: usize = 1024;

/// The compressed flag (FLATCAP, LIBFSNTFS 5.5.1). LIBFSNTFS also names `0x00ff` as the
/// compression mask; the one named bit is used here.
pub const FLAG_COMPRESSED: u16 = 0x0001;

/// The encrypted flag.
pub const FLAG_ENCRYPTED: u16 = 0x4000;

/// The sparse flag.
pub const FLAG_SPARSE: u16 = 0x8000;

/// An attribute type, by the codes of `docs/sources.md` ("Attribute type codes").
///
/// The names agree with MS-FSCC 5.2; the codes are secondary only. `0x40` and `0xC0` carry the
/// current name and have an earlier one (`$VOLUME_VERSION`, `$SYMBOLIC_LINK`). A code not listed
/// (including `0x1000` and up, user defined, and the end marker) is [`AttrType::Unknown`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrType {
    /// `0x10` `$STANDARD_INFORMATION`.
    StandardInformation,
    /// `0x20` `$ATTRIBUTE_LIST`.
    AttributeList,
    /// `0x30` `$FILE_NAME`.
    FileName,
    /// `0x40` `$OBJECT_ID` (earlier `$VOLUME_VERSION`).
    ObjectId,
    /// `0x50` `$SECURITY_DESCRIPTOR`.
    SecurityDescriptor,
    /// `0x60` `$VOLUME_NAME`.
    VolumeName,
    /// `0x70` `$VOLUME_INFORMATION`.
    VolumeInformation,
    /// `0x80` `$DATA`.
    Data,
    /// `0x90` `$INDEX_ROOT`.
    IndexRoot,
    /// `0xA0` `$INDEX_ALLOCATION`.
    IndexAllocation,
    /// `0xB0` `$BITMAP`.
    Bitmap,
    /// `0xC0` `$REPARSE_POINT` (earlier `$SYMBOLIC_LINK`).
    ReparsePoint,
    /// `0xD0` `$EA_INFORMATION`.
    EaInformation,
    /// `0xE0` `$EA`.
    Ea,
    /// `0xF0` `$PROPERTY_SET`.
    PropertySet,
    /// `0x100` `$LOGGED_UTILITY_STREAM`.
    LoggedUtilityStream,
    /// Any other code, carried and never refused.
    Unknown(u32),
}

impl AttrType {
    /// The type for a code.
    #[must_use]
    pub const fn from_code(code: u32) -> Self {
        match code {
            0x10 => Self::StandardInformation,
            0x20 => Self::AttributeList,
            0x30 => Self::FileName,
            0x40 => Self::ObjectId,
            0x50 => Self::SecurityDescriptor,
            0x60 => Self::VolumeName,
            0x70 => Self::VolumeInformation,
            0x80 => Self::Data,
            0x90 => Self::IndexRoot,
            0xA0 => Self::IndexAllocation,
            0xB0 => Self::Bitmap,
            0xC0 => Self::ReparsePoint,
            0xD0 => Self::EaInformation,
            0xE0 => Self::Ea,
            0xF0 => Self::PropertySet,
            0x100 => Self::LoggedUtilityStream,
            other => Self::Unknown(other),
        }
    }

    /// The code of the type.
    #[must_use]
    pub const fn code(self) -> u32 {
        match self {
            Self::StandardInformation => 0x10,
            Self::AttributeList => 0x20,
            Self::FileName => 0x30,
            Self::ObjectId => 0x40,
            Self::SecurityDescriptor => 0x50,
            Self::VolumeName => 0x60,
            Self::VolumeInformation => 0x70,
            Self::Data => 0x80,
            Self::IndexRoot => 0x90,
            Self::IndexAllocation => 0xA0,
            Self::Bitmap => 0xB0,
            Self::ReparsePoint => 0xC0,
            Self::EaInformation => 0xD0,
            Self::Ea => 0xE0,
            Self::PropertySet => 0xF0,
            Self::LoggedUtilityStream => 0x100,
            Self::Unknown(code) => code,
        }
    }
}

/// UTF-16LE text borrowed from the volume: an attribute name or a file name.
///
/// The units are carried as stored; an unpaired surrogate is never refused. Use [`Utf16Le::units`]
/// to compare exactly and [`Utf16Le::to_string_lossy`] to display (each unpaired surrogate becomes
/// U+FFFD, so two different names can decode to the same string).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Utf16Le<'a> {
    bytes: &'a [u8],
}

impl<'a> Utf16Le<'a> {
    /// Wrap bytes; a trailing odd byte is ignored by every accessor.
    pub(crate) const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// The number of UTF-16 units.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.bytes.len() / 2
    }

    /// Whether there are no units.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The UTF-16 units in order.
    pub fn units(&self) -> impl Iterator<Item = u16> + 'a {
        self.bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
    }

    /// The text with every unpaired surrogate replaced by U+FFFD.
    #[must_use]
    pub fn to_string_lossy(&self) -> String {
        char::decode_utf16(self.units())
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    }
}

/// The attribute flags field (offset 12), raw, with the three named bits decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttrFlags(pub u16);

impl AttrFlags {
    /// The raw field.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// `0x0001`.
    #[must_use]
    pub const fn compressed(self) -> bool {
        self.0 & FLAG_COMPRESSED != 0
    }

    /// `0x4000`.
    #[must_use]
    pub const fn encrypted(self) -> bool {
        self.0 & FLAG_ENCRYPTED != 0
    }

    /// `0x8000`.
    #[must_use]
    pub const fn sparse(self) -> bool {
        self.0 & FLAG_SPARSE != 0
    }
}

/// The form of an attribute: its value in the record, or described by a run list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form<'a> {
    /// Resident: the value lies inside the attribute.
    Resident {
        /// The value bytes, wholly inside the attribute.
        value: &'a [u8],
        /// The indexed flag (offset 22), true when the byte is non-zero.
        indexed: bool,
    },
    /// Non-resident: the content is in clusters named by the run list.
    NonResident {
        /// First VCN covered by this extent (offset 16), raw.
        first_vcn: u64,
        /// Last VCN covered (offset 24), raw; all ones means "none" for an empty attribute.
        last_vcn: u64,
        /// Offset of the run list inside the attribute (offset 32).
        runs_offset: u16,
        /// The run list bytes: from `runs_offset` to the end of the attribute, to be decoded by
        /// the `runs` module (the terminator is not searched for here).
        runs: &'a [u8],
        /// The compression unit field (offset 34), raw.
        compression_unit: u16,
        /// Allocated size in bytes (offset 40).
        allocated: u64,
        /// Real size in bytes (offset 48).
        real: u64,
        /// Initialized size in bytes (offset 56).
        initialized: u64,
        /// Total allocated size (offset 64), present only when the compression unit is non-zero
        /// and the attribute is long enough to hold it.
        total_allocated: Option<u64>,
    },
}

/// One attribute of a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attribute<'a> {
    type_code: u32,
    name: Utf16Le<'a>,
    flags: AttrFlags,
    id: u16,
    form: Form<'a>,
    raw: &'a [u8],
}

impl<'a> Attribute<'a> {
    /// The raw type code.
    #[must_use]
    pub const fn type_code(&self) -> u32 {
        self.type_code
    }

    /// The type, with [`AttrType::Unknown`] for a code that is not listed.
    #[must_use]
    pub const fn attr_type(&self) -> AttrType {
        AttrType::from_code(self.type_code)
    }

    /// The attribute name (empty for an unnamed attribute such as the default `$DATA`), as
    /// UTF-16 units; decode with [`Utf16Le::to_string_lossy`].
    #[must_use]
    pub const fn name(&self) -> Utf16Le<'a> {
        self.name
    }

    /// The flags field.
    #[must_use]
    pub const fn flags(&self) -> AttrFlags {
        self.flags
    }

    /// The attribute id (offset 14).
    #[must_use]
    pub const fn id(&self) -> u16 {
        self.id
    }

    /// The resident or non-resident part.
    #[must_use]
    pub const fn form(&self) -> Form<'a> {
        self.form
    }

    /// The whole attribute, header included.
    #[must_use]
    pub const fn bytes(&self) -> &'a [u8] {
        self.raw
    }

    /// Refuse an encrypted attribute: there is no EFS support, so its content cannot be read.
    /// The flag alone is exposed by [`AttrFlags::encrypted`]; ask here before reading content.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when the encrypted flag is set.
    pub const fn require_readable(&self) -> Result<(), Error> {
        if self.flags.encrypted() {
            Err(Error::Unsupported("encrypted attribute content"))
        } else {
            Ok(())
        }
    }

    /// Check a non-resident attribute's VCN range against its allocated size for a volume whose
    /// clusters are `cluster_size` bytes. A resident attribute passes.
    ///
    /// The extent covers `last_vcn + 1 - first_vcn` clusters (an all-ones last VCN with first VCN
    /// 0 is an empty extent). The allocated size field describes the whole attribute and is only
    /// stated for the extent with first VCN 0, so only that extent is checked, and only that the
    /// allocated size holds at least the clusters of the extent: equality holds for an attribute
    /// in one extent, but the sources do not say it must, so it is not demanded.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a zero cluster size; [`Error::Corrupt`] when the last VCN is more
    /// than one below the first, or the allocated size is smaller than the extent.
    pub fn check_allocation(&self, cluster_size: u64) -> Result<(), Error> {
        let Form::NonResident {
            first_vcn,
            last_vcn,
            allocated,
            ..
        } = self.form
        else {
            return Ok(());
        };
        if cluster_size == 0 {
            return Err(Error::Invalid("cluster size"));
        }
        let end = last_vcn.wrapping_add(1);
        let count = end
            .checked_sub(first_vcn)
            .ok_or(Error::Corrupt("last VCN before the first VCN"))?;
        if first_vcn == 0 {
            let need = count
                .checked_mul(cluster_size)
                .ok_or(Error::Corrupt("VCN range overflows"))?;
            if allocated < need {
                return Err(Error::Corrupt("allocated size below the VCN range"));
            }
        }
        Ok(())
    }
}

/// Walk the attributes of a fixed-up record. See the module documentation for the rules.
///
/// `region` is the record from the first-attribute offset to the bytes-in-use limit.
#[must_use]
pub const fn walk(region: &[u8]) -> Walk<'_> {
    Walk {
        rest: region,
        count: 0,
        done: false,
    }
}

/// The iterator returned by [`walk`].
#[derive(Clone, Debug)]
pub struct Walk<'a> {
    rest: &'a [u8],
    count: usize,
    done: bool,
}

impl<'a> Walk<'a> {
    // The `Option` is the iterator item type; every call site returns it directly.
    #[allow(clippy::unnecessary_wraps)]
    fn fail(&mut self, error: Error) -> Option<Result<Attribute<'a>, Error>> {
        self.done = true;
        Some(Err(error))
    }
}

impl<'a> Iterator for Walk<'a> {
    type Item = Result<Attribute<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let Ok(type_code) = u32_at(self.rest, 0) else {
            return self.fail(Error::Corrupt(
                "attribute region ends without an end marker",
            ));
        };
        if type_code == END_MARKER {
            self.done = true;
            return None;
        }
        if self.count >= MAX_ATTRIBUTES {
            return self.fail(Error::Limit("attributes per record"));
        }
        let Ok(length) = u32_at(self.rest, 4) else {
            return self.fail(Error::Corrupt("attribute header past the region"));
        };
        let Ok(length) = usize::try_from(length) else {
            return self.fail(Error::Corrupt("attribute length"));
        };
        if self.rest.len() < COMMON_HEADER_SIZE {
            return self.fail(Error::Corrupt("attribute header past the region"));
        }
        if length == 0 {
            return self.fail(Error::Corrupt("attribute length of zero"));
        }
        if length % 8 != 0 {
            return self.fail(Error::Corrupt("attribute length not a multiple of 8"));
        }
        if length < COMMON_HEADER_SIZE {
            return self.fail(Error::Corrupt("attribute shorter than its header"));
        }
        let (Some(raw), Some(rest)) = (self.rest.get(..length), self.rest.get(length..)) else {
            return self.fail(Error::Corrupt("attribute runs past the region"));
        };
        self.rest = rest;
        self.count += 1;
        Some(parse(raw))
    }
}

/// Parse one attribute whose framing (length) is already checked: `raw` is exactly the attribute.
fn parse(raw: &[u8]) -> Result<Attribute<'_>, Error> {
    let type_code = u32_at(raw, 0)?;
    let nonresident = u8_at(raw, 8)?;
    let name_len = usize::from(u8_at(raw, 9)?);
    let name_off = usize::from(u16_at(raw, 10)?);
    let flags = AttrFlags(u16_at(raw, 12)?);
    let id = u16_at(raw, 14)?;

    let (form, header_end) = match nonresident {
        0 => (parse_resident(raw)?, RESIDENT_HEADER_SIZE),
        1 => (parse_nonresident(raw)?, NONRESIDENT_HEADER_SIZE),
        _ => return Err(Error::Invalid("non-resident flag")),
    };
    let name = if name_len == 0 {
        Utf16Le::new(&[])
    } else {
        if name_off < header_end {
            return Err(Error::Corrupt("attribute name inside the header"));
        }
        let end = name_len
            .checked_mul(2)
            .and_then(|bytes| name_off.checked_add(bytes))
            .ok_or(Error::Corrupt("attribute name length"))?;
        let bytes = raw
            .get(name_off..end)
            .ok_or(Error::Corrupt("attribute name past the attribute"))?;
        Utf16Le::new(bytes)
    };

    Ok(Attribute {
        type_code,
        name,
        flags,
        id,
        form,
        raw,
    })
}

fn parse_resident(raw: &[u8]) -> Result<Form<'_>, Error> {
    if raw.len() < RESIDENT_HEADER_SIZE {
        return Err(Error::Corrupt("resident header past the attribute"));
    }
    let value_len =
        usize::try_from(u32_at(raw, 16)?).map_err(|_| Error::Corrupt("resident value length"))?;
    let value_off = usize::from(u16_at(raw, 20)?);
    let indexed = u8_at(raw, 22)? != 0;
    if value_off < RESIDENT_HEADER_SIZE {
        return Err(Error::Corrupt("resident value inside the header"));
    }
    let end = value_off
        .checked_add(value_len)
        .ok_or(Error::Corrupt("resident value length"))?;
    let value = raw
        .get(value_off..end)
        .ok_or(Error::Corrupt("resident value outside the attribute"))?;
    Ok(Form::Resident { value, indexed })
}

fn parse_nonresident(raw: &[u8]) -> Result<Form<'_>, Error> {
    if raw.len() < NONRESIDENT_HEADER_SIZE {
        return Err(Error::Corrupt("non-resident header past the attribute"));
    }
    let first_vcn = u64_at(raw, 16)?;
    let last_vcn = u64_at(raw, 24)?;
    let runs_offset = u16_at(raw, 32)?;
    let compression_unit = u16_at(raw, 34)?;
    let allocated = u64_at(raw, 40)?;
    let real = u64_at(raw, 48)?;
    let initialized = u64_at(raw, 56)?;

    if initialized > real || real > allocated {
        return Err(Error::Corrupt("sizes out of order"));
    }
    if last_vcn.wrapping_add(1) < first_vcn {
        return Err(Error::Corrupt("last VCN before the first VCN"));
    }
    let runs_start = usize::from(runs_offset);
    if runs_start < NONRESIDENT_HEADER_SIZE {
        return Err(Error::Corrupt("run list inside the header"));
    }
    let runs = raw
        .get(runs_start..)
        .ok_or(Error::Corrupt("run list outside the attribute"))?;
    let total_allocated = if compression_unit != 0 && raw.len() >= NONRESIDENT_HEADER_SIZE + 8 {
        Some(u64_at(raw, NONRESIDENT_HEADER_SIZE)?)
    } else {
        None
    };
    Ok(Form::NonResident {
        first_vcn,
        last_vcn,
        runs_offset,
        runs,
        compression_unit,
        allocated,
        real,
        initialized,
        total_allocated,
    })
}

/// Size of the base form of `$STANDARD_INFORMATION` (FLATCAP `standard_information.html`: minimum 48).
pub const STANDARD_INFORMATION_BASE_SIZE: usize = 48;

/// Size of the long form, which adds the owner, security, quota and USN fields (FLATCAP: maximum 72).
pub const STANDARD_INFORMATION_LONG_SIZE: usize = 72;

/// The 2K-era fields of the long form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StandardInformationExt {
    /// Owner id (offset 0x30).
    pub owner_id: u32,
    /// Security id (offset 0x34).
    pub security_id: u32,
    /// Quota charged (offset 0x38).
    pub quota_charged: u64,
    /// Update sequence number (offset 0x40).
    pub usn: u64,
}

/// `$STANDARD_INFORMATION`, from the layout under "Build notes" in `docs/sources.md` (FLATCAP only;
/// one real volume showed 48-byte and 72-byte values). Timestamps and flags are raw: converting
/// a time is the caller's.
///
/// A value of at least 48 bytes is accepted; the extension is present only when the value holds the
/// whole 72-byte long form (a length between the two is read as the base form, a choice).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StandardInformation {
    /// Creation time (offset 0x00), raw.
    pub created: u64,
    /// Last data change (offset 0x08), raw.
    pub altered: u64,
    /// MFT record change (offset 0x10), raw.
    pub mft_changed: u64,
    /// Last access (offset 0x18), raw.
    pub accessed: u64,
    /// DOS file permissions (offset 0x20), raw bits.
    pub flags: u32,
    /// Maximum number of versions (offset 0x24).
    pub max_versions: u32,
    /// Version number (offset 0x28).
    pub version: u32,
    /// Class id (offset 0x2C).
    pub class_id: u32,
    /// The long-form fields, when the value is long enough.
    pub ext: Option<StandardInformationExt>,
}

impl StandardInformation {
    /// Parse a resident `$STANDARD_INFORMATION` value.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] when the value is shorter than 48 bytes.
    pub fn parse(value: &[u8]) -> Result<Self, Error> {
        let ext = if value.len() >= STANDARD_INFORMATION_LONG_SIZE {
            Some(StandardInformationExt {
                owner_id: u32_at(value, 0x30)?,
                security_id: u32_at(value, 0x34)?,
                quota_charged: u64_at(value, 0x38)?,
                usn: u64_at(value, 0x40)?,
            })
        } else {
            None
        };
        Ok(Self {
            created: u64_at(value, 0x00)?,
            altered: u64_at(value, 0x08)?,
            mft_changed: u64_at(value, 0x10)?,
            accessed: u64_at(value, 0x18)?,
            flags: u32_at(value, 0x20)?,
            max_versions: u32_at(value, 0x24)?,
            version: u32_at(value, 0x28)?,
            class_id: u32_at(value, 0x2C)?,
            ext,
        })
    }
}
