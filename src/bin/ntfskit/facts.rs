//! What `stat` and `extract --streams` know about one file: its names, `$DATA` streams and times,
//! gathered from the base record and, when it has an `$ATTRIBUTE_LIST`, from the extension
//! records the list names. Only the library's public API is used.
//!
//! The list is bounded before it is read ([`MAX_LIST_BYTES`], and the entry cap of
//! [`attrlist::walk`]); at most [`MAX_EXTENSION_RECORDS`] distinct extension records are read, and
//! only those holding an attribute that is wanted. An extension record must be in use, carry this
//! record (index and sequence number) as its base reference, have the sequence number the list
//! entry states, and hold the attribute the entry describes. A list inside an extension record is
//! ignored, so no cycle can loop.

use std::collections::HashMap;

use ntfskit::attr::{self, AttrType, Attribute, Form, StandardInformation};
use ntfskit::attrlist::{self, ListEntry};
use ntfskit::filename::{FileName, Namespace};
use ntfskit::record::FileRecord;
use ntfskit::volume::{MAX_EXTENSION_RECORDS, MAX_LIST_BYTES, Volume};
use ntfskit::{ByteSource, Error};

pub struct NameInfo {
    pub parent: u64,
    pub namespace: Namespace,
    pub name: String,
    pub flags: u32,
}

#[allow(clippy::struct_excessive_bools)]
pub struct StreamInfo {
    /// The name (empty for the unnamed stream), with U+FFFD for an unpaired surrogate.
    pub name: String,
    /// Whether `name` is exactly the name on the volume. The library looks streams up by `&str`,
    /// so a name that is not valid UTF-16 cannot be opened.
    pub exact_name: bool,
    pub resident: bool,
    pub allocated: Option<u64>,
    pub compressed: bool,
    pub sparse: bool,
    pub encrypted: bool,
}

#[derive(Default)]
pub struct Facts {
    pub names: Vec<NameInfo>,
    pub streams: Vec<StreamInfo>,
    pub times: Option<StandardInformation>,
    pub reparse_attribute: bool,
}

/// How much to gather: `extract` needs the streams only, so names do not count against the caps.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Want {
    All,
    Streams,
}

impl Facts {
    fn add(&mut self, attribute: &Attribute<'_>) -> Result<(), Error> {
        match (attribute.attr_type(), attribute.form()) {
            (AttrType::FileName, Form::Resident { value, .. }) => {
                let name = FileName::parse(value)?;
                self.names.push(NameInfo {
                    parent: name.parent_index(),
                    namespace: name.namespace,
                    name: name.name.to_string_lossy(),
                    flags: name.flags,
                });
            }
            (AttrType::StandardInformation, Form::Resident { value, .. })
                if self.times.is_none() =>
            {
                self.times = Some(StandardInformation::parse(value)?);
            }
            (AttrType::ReparsePoint, _) => self.reparse_attribute = true,
            (AttrType::Data, form) => {
                let units: Vec<u16> = attribute.name().units().collect();
                let (resident, allocated) = match form {
                    Form::Resident { .. } => (true, None),
                    Form::NonResident { allocated, .. } => (false, Some(allocated)),
                };
                self.streams.push(StreamInfo {
                    name: attribute.name().to_string_lossy(),
                    exact_name: String::from_utf16(&units).is_ok(),
                    resident,
                    allocated,
                    compressed: attribute.flags().compressed(),
                    sparse: attribute.flags().sparse(),
                    encrypted: attribute.flags().encrypted(),
                });
            }
            _ => {}
        }
        Ok(())
    }
}

/// The bytes of the record's attribute list, or `None` when it has none.
fn list_value<S: ByteSource>(
    volume: &Volume<S>,
    index: u64,
    record: &FileRecord,
) -> Result<Option<Vec<u8>>, Error> {
    let mut has_list = false;
    for item in attr::walk(record.attributes_region()) {
        has_list |= item?.attr_type() == AttrType::AttributeList;
    }
    if !has_list {
        return Ok(None);
    }
    let stream = volume
        .stream_of(index, AttrType::AttributeList, "")?
        .ok_or(Error::Corrupt("attribute list vanished"))?;
    if stream.size() > MAX_LIST_BYTES {
        return Err(Error::Limit("attribute list size"));
    }
    let len = usize::try_from(stream.size()).map_err(|_| Error::Limit("attribute list size"))?;
    let mut value = vec![0u8; len];
    stream.read_at(volume.source(), 0, &mut value)?;
    Ok(Some(value))
}

/// The most records whose answer [`ReparseCache`] keeps; past it, answers are not kept.
pub const MAX_CACHED: usize = 65_536;

/// Whether a file has a `$REPARSE_POINT`: in its base record, or only listed in its
/// `$ATTRIBUTE_LIST` (the attribute is then in an extension record, which is not read). As the
/// library's path resolution does, under the same caps; the whole list is walked, so a malformed
/// one is an error.
///
/// The list (up to [`MAX_LIST_BYTES`]) is read only for a record that has one, and once per
/// record: a file with many hard links is met once per name, and the answer is kept (for at most
/// [`MAX_CACHED`] records).
#[derive(Default)]
pub struct ReparseCache {
    answers: HashMap<u64, bool>,
}

impl ReparseCache {
    pub fn has_reparse<S: ByteSource>(
        &mut self,
        volume: &Volume<S>,
        index: u64,
        record: &FileRecord,
    ) -> Result<bool, Error> {
        for item in attr::walk(record.attributes_region()) {
            if item?.attr_type() == AttrType::ReparsePoint {
                return Ok(true);
            }
        }
        if let Some(&answer) = self.answers.get(&index) {
            return Ok(answer);
        }
        let Some(value) = list_value(volume, index, record)? else {
            return Ok(false);
        };
        let mut found = false;
        for entry in attrlist::walk(&value) {
            found |= entry?.attr_type() == AttrType::ReparsePoint;
        }
        if self.answers.len() < MAX_CACHED {
            self.answers.insert(index, found);
        }
        Ok(found)
    }
}

/// Read extension record `at` of the base record `index` and check that it belongs to it.
fn extension<S: ByteSource>(
    volume: &Volume<S>,
    at: u64,
    index: u64,
    base: &FileRecord,
) -> Result<FileRecord, Error> {
    let record = volume.read_record(at)?;
    if !record.in_use() {
        return Err(Error::Corrupt("extension record is not in use"));
    }
    let back = record.base_reference();
    if back.index() != index {
        return Err(Error::Corrupt("extension record names another base record"));
    }
    back.check_against(base)?;
    Ok(record)
}

/// The attribute of `holder` that the list entry describes.
fn find<'a>(holder: &'a FileRecord, entry: &ListEntry<'_>) -> Result<Attribute<'a>, Error> {
    for item in attr::walk(holder.attributes_region()) {
        let attribute = item?;
        if attribute.type_code() == entry.type_code()
            && attribute.id() == entry.id()
            && attribute.name().units().eq(entry.name().units())
        {
            return Ok(attribute);
        }
    }
    Err(Error::Corrupt(
        "list entry names an attribute that is not in its record",
    ))
}

/// Gather the facts of record `index` (`record` is that record, already read and in use).
pub fn gather<S: ByteSource>(
    volume: &Volume<S>,
    index: u64,
    record: &FileRecord,
    want: Want,
) -> Result<Facts, Error> {
    let mut facts = Facts::default();
    let Some(value) = list_value(volume, index, record)? else {
        for item in attr::walk(record.attributes_region()) {
            facts.add(&item?)?;
        }
        return Ok(facts);
    };
    let mut loaded: Vec<(u64, FileRecord)> = Vec::new();
    // `$DATA` names seen at VCN 0, and those of later extents.
    let mut heads: Vec<Vec<u16>> = Vec::new();
    let mut tails: Vec<Vec<u16>> = Vec::new();
    for item in attrlist::walk(&value) {
        let entry = item?;
        match entry.attr_type() {
            AttrType::Data => {}
            AttrType::FileName | AttrType::StandardInformation if want == Want::All => {}
            AttrType::ReparsePoint => {
                facts.reparse_attribute = true;
                continue;
            }
            _ => continue,
        }
        // A later extent of a stream: the one at VCN 0 describes it, so its record is not read.
        if entry.starting_vcn() != 0 {
            if entry.attr_type() == AttrType::Data {
                tails.push(entry.name().units().collect());
            }
            continue;
        }
        let at = entry.reference().index();
        let holder = if at == index {
            record
        } else {
            let slot = if let Some(slot) = loaded.iter().position(|(i, _)| *i == at) {
                slot
            } else {
                if loaded.len() >= MAX_EXTENSION_RECORDS {
                    return Err(Error::Limit("extension records"));
                }
                loaded.push((at, extension(volume, at, index, record)?));
                loaded.len() - 1
            };
            &loaded[slot].1
        };
        entry.reference().check_against(holder)?;
        let attribute = find(holder, &entry)?;
        if let Form::NonResident { first_vcn, .. } = attribute.form() {
            if first_vcn != 0 {
                return Err(Error::Corrupt(
                    "list entry starting VCN differs from the attribute",
                ));
            }
        }
        if entry.attr_type() == AttrType::Data {
            heads.push(entry.name().units().collect());
        }
        facts.add(&attribute)?;
    }
    if tails.iter().any(|name| !heads.contains(name)) {
        return Err(Error::Corrupt("stream has no extent starting at VCN 0"));
    }
    Ok(facts)
}

#[cfg(test)]
#[path = "../../../tests/cli_support/mod.rs"]
mod support;

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// An image that counts the reads that touch cluster 280, where `many.txt`'s list lives.
    struct Counting {
        bytes: Vec<u8>,
        list_reads: Cell<u32>,
    }

    impl ByteSource for Counting {
        fn len(&self) -> u64 {
            self.bytes.len() as u64
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
            let (from, to) = (280 * 1024, 281 * 1024);
            if offset < to && offset + buf.len() as u64 > from {
                self.list_reads.set(self.list_reads.get() + 1);
            }
            self.bytes.as_slice().read_at(offset, buf)
        }
    }

    #[test]
    fn many_names_of_one_record_read_its_attribute_list_once() {
        let bytes = support::build(support::Opts {
            upcase: true,
            many_links: 3,
            ..support::Opts::default()
        });
        let source = Counting {
            bytes,
            list_reads: Cell::new(0),
        };
        let volume = Volume::open(source).unwrap();
        let record = volume.read_record(59).unwrap();
        let mut cache = ReparseCache::default();
        for _ in 0..50 {
            assert!(!cache.has_reparse(&volume, 59, &record).unwrap());
        }
        assert_eq!(volume.source().list_reads.get(), 1);
        // A record without a list never reads one.
        let hello = volume.read_record(6).unwrap();
        assert!(!cache.has_reparse(&volume, 6, &hello).unwrap());
        assert_eq!(volume.source().list_reads.get(), 1);
    }
}
