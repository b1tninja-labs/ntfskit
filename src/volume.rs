//! A volume: the boot sector, the `$MFT` stream and a reader for the streams of file records.
//!
//! Everything here is built from the modules below it and from the secondary layouts recorded in
//! `docs/sources.md` (rows `ntfs.mft.bootstrap` and `ntfs.read.stream`); no real volume has been
//! read yet.
//!
//! Choices made here, where the sources are silent:
//!
//! - Record 0 is the `$MFT` record: its location comes from the boot sector (LIBFSNTFS 4), and its
//!   unnamed `$DATA` runs describe the whole MFT. A record 0 that carries an `$ATTRIBUTE_LIST` is
//!   `Unsupported` (the `$MFT` stream is needed to read any extension record).
//! - [`Volume::stream_of`] follows an `$ATTRIBUTE_LIST` (row `ntfs.attrlist`); [`Volume::stream`],
//!   which is given only a record and so cannot name the record's index, still refuses a record
//!   that has one. Only the list's own entries are followed: an extension record's own list is
//!   ignored, and each distinct extension record is read once, so no cycle can loop. At most
//!   [`MAX_EXTENSION_RECORDS`] distinct extension records are named per list and the list value is
//!   at most [`MAX_LIST_BYTES`] bytes. Extension records must be in use and name the base record's
//!   index as their base reference (the base reference's sequence is not compared). Every list
//!   entry naming the requested type and name must find an attribute with that type, name and id
//!   in the record it names (the base record when it names the base's own index), carry the
//!   record's sequence number, and, for a non-resident attribute, start at that attribute's first
//!   VCN. A resident attribute must have exactly one such entry.
//! - Fix-ups use the 512-byte stride ([`fixup::DEFAULT_BLOCK_SIZE`]) whatever the sector size; the
//!   4Kn stride is an open question in `docs/sources.md`.
//! - A stream whose first VCN is not 0 (a continuation extent), a compressed stream and an encrypted
//!   stream are `Unsupported`.
//! - Bytes at or past the initialized size, and bytes in sparse runs, read as zeros. A read past the
//!   real size is an error.
//! - At most [`MAX_RUNS`] runs are decoded per stream.

use alloc::vec;
use alloc::vec::Vec;

use crate::Error;
use crate::attr::{self, AttrType, Attribute, Form};
use crate::attrlist;
use crate::boot::BootSector;
use crate::fixup;
use crate::record::FileRecord;
use crate::runs::{self, Limits, Run};
use crate::source::ByteSource;

/// Most runs decoded for one stream (a crate cap, not a format rule).
pub const MAX_RUNS: usize = 65_536;

/// Most distinct extension records one attribute list may name (a crate cap, not a format rule).
pub const MAX_EXTENSION_RECORDS: usize = 64;

/// Largest `$ATTRIBUTE_LIST` value read, in bytes (a crate cap, not a format rule).
pub const MAX_LIST_BYTES: u64 = 1 << 20;

/// The content of one attribute, ready to be read at an offset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    data: Data,
    size: u64,
    initialized: u64,
    cluster_size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Data {
    Resident(Vec<u8>),
    NonResident(Vec<Run>),
}

impl Stream {
    /// Build a stream from an attribute of a record on a volume with `boot`'s geometry.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for an encrypted, compressed or continuation-extent attribute;
    /// [`Error::Corrupt`] when the runs do not match the declared allocation or sizes.
    pub fn from_attribute(attribute: &Attribute<'_>, boot: &BootSector) -> Result<Self, Error> {
        attribute.require_readable()?;
        let cluster_size = u64::from(boot.cluster_size());
        match attribute.form() {
            Form::Resident { value, .. } => Ok(Self {
                data: Data::Resident(value.to_vec()),
                size: value.len() as u64,
                initialized: value.len() as u64,
                cluster_size,
            }),
            Form::NonResident { first_vcn, .. } => {
                if first_vcn != 0 {
                    return Err(Error::Unsupported("continuation extent"));
                }
                Self::from_extents(core::slice::from_ref(attribute), boot)
            }
        }
    }

    /// Build a non-resident stream from its extents: the attributes of one type and name, found in
    /// the base record and in extension records (an attribute that outgrew its record is split
    /// into extents, each with its own first and last VCN and run list).
    ///
    /// The extents are put in VCN order, decoded with the VCN where each starts and concatenated.
    /// **Choice** (the sources are silent; the secondary documents put the sizes in the first
    /// extent): the real, initialized and allocated sizes are taken from the extent whose first VCN
    /// is 0 and the sizes of the others are ignored.
    ///
    /// # Errors
    ///
    /// [`Error::Corrupt`] when there is no extent, an extent is resident, no extent starts at VCN 0,
    /// the extents are not contiguous (a gap, an overlap or a repeat), or the runs and sizes
    /// disagree; [`Error::Unsupported`] for an encrypted or compressed extent; [`Error::Limit`]
    /// past [`MAX_RUNS`] runs in all; errors of the run decoder.
    pub fn from_extents(attributes: &[Attribute<'_>], boot: &BootSector) -> Result<Self, Error> {
        let cluster_size = u64::from(boot.cluster_size());
        let mut extents: Vec<(&Attribute<'_>, u64, u64)> = Vec::with_capacity(attributes.len());
        for attribute in attributes {
            attribute.require_readable()?;
            let Form::NonResident {
                first_vcn,
                last_vcn,
                ..
            } = attribute.form()
            else {
                return Err(Error::Corrupt("resident attribute among the extents"));
            };
            extents.push((attribute, first_vcn, last_vcn));
        }
        extents.sort_by_key(|&(_, first_vcn, _)| first_vcn);
        let Some(&(head, 0, _)) = extents.first() else {
            return Err(Error::Corrupt("stream has no extent starting at VCN 0"));
        };
        let Form::NonResident {
            real,
            initialized,
            allocated,
            ..
        } = head.form()
        else {
            return Err(Error::Corrupt("resident attribute among the extents"));
        };
        let limits = Limits {
            max_runs: MAX_RUNS,
            total_clusters: boot.volume_size() / cluster_size,
        };
        let mut all: Vec<Run> = Vec::new();
        let mut next_vcn = 0u64;
        for &(attribute, first_vcn, last_vcn) in &extents {
            let Form::NonResident {
                runs: run_bytes, ..
            } = attribute.form()
            else {
                return Err(Error::Corrupt("resident attribute among the extents"));
            };
            if attribute.flags().compressed() {
                return Err(Error::Unsupported("compressed stream"));
            }
            if first_vcn != next_vcn {
                return Err(Error::Corrupt("extents are not contiguous"));
            }
            attribute.check_allocation(cluster_size)?;
            let budget = Limits {
                max_runs: MAX_RUNS - all.len(),
                ..limits
            };
            let list = runs::decode(run_bytes, first_vcn, budget)?;
            // `last_vcn` all ones is the empty attribute; otherwise the runs cover first..=last.
            let end = last_vcn.wrapping_add(1);
            runs::check_allocation(&list, end - first_vcn)?;
            all.extend(list);
            next_vcn = end;
        }
        let covered = next_vcn
            .checked_mul(cluster_size)
            .ok_or(Error::Corrupt("stream size overflows"))?;
        if real > covered || allocated > covered {
            return Err(Error::Corrupt("stream larger than its runs"));
        }
        Ok(Self {
            data: Data::NonResident(all),
            size: real,
            initialized,
            cluster_size,
        })
    }

    /// The real size of the stream in bytes.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Fill `buf` with the bytes at `offset`.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when the range reaches past [`size`](Self::size); [`Error::Corrupt`] when a
    /// cluster inside the size has no run; errors of the source.
    pub fn read_at<S: ByteSource + ?Sized>(
        &self,
        source: &S,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<(), Error> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(Error::Invalid("read range overflows"))?;
        if end > self.size {
            return Err(Error::Invalid("read past the end of the stream"));
        }
        match &self.data {
            Data::Resident(bytes) => {
                let start = usize::try_from(offset).map_err(|_| Error::Truncated)?;
                let stop = usize::try_from(end).map_err(|_| Error::Truncated)?;
                buf.copy_from_slice(bytes.get(start..stop).ok_or(Error::Truncated)?);
                Ok(())
            }
            Data::NonResident(list) => self.read_runs(list, source, offset, buf),
        }
    }

    fn read_runs<S: ByteSource + ?Sized>(
        &self,
        list: &[Run],
        source: &S,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<(), Error> {
        let mut pos = offset;
        let mut done = 0usize;
        while done < buf.len() {
            let want = (buf.len() - done) as u64;
            let vcn = pos / self.cluster_size;
            let within = pos % self.cluster_size;
            let (lcn, remaining) =
                runs::lookup(list, vcn).ok_or(Error::Corrupt("cluster without a run"))?;
            let run_bytes = remaining
                .checked_mul(self.cluster_size)
                .and_then(|b| b.checked_sub(within))
                .ok_or(Error::Corrupt("run length overflows"))?;
            let mut take = want.min(run_bytes);
            // Bytes at or past the initialized size read as zeros, so a chunk never straddles it.
            let zero = lcn.is_none() || pos >= self.initialized;
            if !zero {
                take = take.min(self.initialized - pos);
            }
            let take_len = usize::try_from(take).map_err(|_| Error::Limit("read length"))?;
            let out = buf.get_mut(done..done + take_len).ok_or(Error::Truncated)?;
            if zero {
                out.fill(0);
            } else if let Some(lcn) = lcn {
                let at = lcn
                    .checked_mul(self.cluster_size)
                    .and_then(|b| b.checked_add(within))
                    .ok_or(Error::Corrupt("cluster offset overflows"))?;
                source.read_at(at, out)?;
            }
            done += take_len;
            pos += take;
        }
        Ok(())
    }
}

/// An opened volume: geometry plus the `$MFT` stream.
#[derive(Debug)]
pub struct Volume<S> {
    source: S,
    boot: BootSector,
    mft: Stream,
}

impl<S: ByteSource> Volume<S> {
    /// Read the boot sector and record 0 and take the `$MFT` stream from the latter.
    ///
    /// # Errors
    ///
    /// Any error of the boot sector, the record or the stream; [`Error::Corrupt`] when record 0 is
    /// not in use or has no unnamed `$DATA`; [`Error::Unsupported`] when it has an `$ATTRIBUTE_LIST`.
    pub fn open(source: S) -> Result<Self, Error> {
        let boot = BootSector::read(&source)?;
        let size = usize::try_from(boot.mft_record_size()).map_err(|_| Error::Limit("record"))?;
        let mut raw = vec![0u8; size];
        source.read_at(boot.mft_offset(), &mut raw)?;
        let record = FileRecord::parse(&raw, fixup::DEFAULT_BLOCK_SIZE)?;
        if !record.in_use() {
            return Err(Error::Corrupt("record 0 is not in use"));
        }
        let mft = find_stream(&record, &boot, AttrType::Data, "")?
            .ok_or(Error::Corrupt("record 0 has no data stream"))?;
        Ok(Self { source, boot, mft })
    }

    /// The boot sector.
    #[must_use]
    pub const fn boot(&self) -> &BootSector {
        &self.boot
    }

    /// The source the volume reads from.
    #[must_use]
    pub const fn source(&self) -> &S {
        &self.source
    }

    /// Read record number `index` of the MFT.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when the record lies past the end of the MFT; record and stream errors.
    pub fn read_record(&self, index: u64) -> Result<FileRecord, Error> {
        let record_size = u64::from(self.boot.mft_record_size());
        let start = index
            .checked_mul(record_size)
            .ok_or(Error::Invalid("record index overflows"))?;
        let size = usize::try_from(record_size).map_err(|_| Error::Limit("record"))?;
        let mut raw = vec![0u8; size];
        self.mft.read_at(&self.source, start, &mut raw)?;
        FileRecord::parse(&raw, fixup::DEFAULT_BLOCK_SIZE)
    }

    /// The stream of type `ty` and `name` in `record`, if it has one.
    ///
    /// # Errors
    ///
    /// Attribute and stream errors; [`Error::Unsupported`] when the record has an
    /// `$ATTRIBUTE_LIST` (use [`stream_of`](Self::stream_of), which knows the record's index).
    pub fn stream(
        &self,
        record: &FileRecord,
        ty: AttrType,
        name: &str,
    ) -> Result<Option<Stream>, Error> {
        find_stream(record, &self.boot, ty, name)
    }

    /// The stream of type `ty` and `name` in record number `index`, following the record's
    /// `$ATTRIBUTE_LIST` into extension records when it has one, so a stream whose extents spill
    /// out of the base record is assembled (see the module documentation for the rules).
    ///
    /// Asking for the `$ATTRIBUTE_LIST` itself returns the list's own stream.
    ///
    /// # Errors
    ///
    /// Errors of [`read_record`](Self::read_record), of the attributes and of the stream;
    /// [`Error::Corrupt`] when an extension record is not in use, names another base record, or
    /// lacks the attribute its list entry describes, or when the extents are not contiguous;
    /// [`Error::Invalid`] for an entry whose sequence number is stale; [`Error::Limit`] past
    /// [`MAX_EXTENSION_RECORDS`], [`MAX_LIST_BYTES`] or the entry cap of
    /// [`attrlist::MAX_ENTRIES`].
    pub fn stream_of(&self, index: u64, ty: AttrType, name: &str) -> Result<Option<Stream>, Error> {
        let record = self.read_record(index)?;
        match find_list(&record)? {
            None => find_stream(&record, &self.boot, ty, name),
            Some(list) if ty == AttrType::AttributeList => {
                Stream::from_attribute(&list, &self.boot).map(Some)
            }
            Some(list) => self.stream_via_list(&record, index, &list, ty, name),
        }
    }

    fn stream_via_list(
        &self,
        base: &FileRecord,
        index: u64,
        list: &Attribute<'_>,
        ty: AttrType,
        name: &str,
    ) -> Result<Option<Stream>, Error> {
        let value = self.list_value(list)?;
        let mut wanted = Vec::new();
        let mut distinct: Vec<u64> = Vec::new();
        for item in attrlist::walk(&value) {
            let entry = item?;
            let at = entry.reference().index();
            if at != index && !distinct.contains(&at) {
                if distinct.len() >= MAX_EXTENSION_RECORDS {
                    return Err(Error::Limit("extension records"));
                }
                distinct.push(at);
            }
            if entry.type_code() == ty.code() && entry.name().units().eq(name.encode_utf16()) {
                wanted.push(entry);
            }
        }
        // Each distinct record is read once, and only when an entry we want names it.
        let mut loaded: Vec<(u64, FileRecord)> = Vec::new();
        for entry in &wanted {
            let at = entry.reference().index();
            if at == index || loaded.iter().any(|(i, _)| *i == at) {
                continue;
            }
            let extension = self.read_record(at)?;
            if !extension.in_use() {
                return Err(Error::Corrupt("extension record is not in use"));
            }
            if extension.base_reference().index() != index {
                return Err(Error::Corrupt("extension record names another base record"));
            }
            loaded.push((at, extension));
        }
        let mut attributes = Vec::with_capacity(wanted.len());
        for entry in &wanted {
            let at = entry.reference().index();
            let holder = if at == index {
                base
            } else {
                loaded
                    .iter()
                    .find(|(i, _)| *i == at)
                    .map(|(_, r)| r)
                    .ok_or(Error::Corrupt("extension record missing"))?
            };
            entry.reference().check_against(holder)?;
            let mut found = None;
            for item in attr::walk(holder.attributes_region()) {
                let attribute = item?;
                if attribute.type_code() == entry.type_code()
                    && attribute.id() == entry.id()
                    && attribute.name().units().eq(entry.name().units())
                {
                    found = Some(attribute);
                    break;
                }
            }
            let attribute = found.ok_or(Error::Corrupt(
                "list entry names an attribute that is not in its record",
            ))?;
            if let Form::NonResident { first_vcn, .. } = attribute.form() {
                if first_vcn != entry.starting_vcn() {
                    return Err(Error::Corrupt(
                        "list entry starting VCN differs from the attribute",
                    ));
                }
            }
            attributes.push(attribute);
        }
        match attributes.as_slice() {
            [] => Ok(None),
            [only] if matches!(only.form(), Form::Resident { .. }) => {
                Stream::from_attribute(only, &self.boot).map(Some)
            }
            many => Stream::from_extents(many, &self.boot).map(Some),
        }
    }

    /// The value of an `$ATTRIBUTE_LIST` attribute, resident or read through its runs.
    fn list_value(&self, list: &Attribute<'_>) -> Result<Vec<u8>, Error> {
        if let Form::Resident { value, .. } = list.form() {
            return Ok(value.to_vec());
        }
        let stream = Stream::from_attribute(list, &self.boot)?;
        if stream.size() > MAX_LIST_BYTES {
            return Err(Error::Limit("attribute list size"));
        }
        let len = usize::try_from(stream.size()).map_err(|_| Error::Limit("attribute list"))?;
        let mut buf = vec![0u8; len];
        stream.read_at(&self.source, 0, &mut buf)?;
        Ok(buf)
    }

    /// The MFT stream.
    #[must_use]
    pub const fn mft(&self) -> &Stream {
        &self.mft
    }
}

/// The `$ATTRIBUTE_LIST` attribute of `record`, if any; two of them are corrupt.
fn find_list(record: &FileRecord) -> Result<Option<Attribute<'_>>, Error> {
    let mut found = None;
    for item in attr::walk(record.attributes_region()) {
        let attribute = item?;
        if attribute.attr_type() == AttrType::AttributeList {
            if found.is_some() {
                return Err(Error::Corrupt("two attribute lists in one record"));
            }
            found = Some(attribute);
        }
    }
    Ok(found)
}

fn find_stream(
    record: &FileRecord,
    boot: &BootSector,
    ty: AttrType,
    name: &str,
) -> Result<Option<Stream>, Error> {
    let mut found = None;
    for item in attr::walk(record.attributes_region()) {
        let attribute = item?;
        if attribute.attr_type() == AttrType::AttributeList {
            return Err(Error::Unsupported("attribute list (extension records)"));
        }
        if found.is_none()
            && attribute.attr_type() == ty
            && attribute.name().units().eq(name.encode_utf16())
        {
            found = Some(Stream::from_attribute(&attribute, boot)?);
        }
    }
    Ok(found)
}
