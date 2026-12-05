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
//!   `Unsupported` for now (extension records are not followed yet, row `ntfs.attrlist`).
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
use crate::boot::BootSector;
use crate::fixup;
use crate::record::FileRecord;
use crate::runs::{self, Limits, Run};
use crate::source::ByteSource;

/// Most runs decoded for one stream (a crate cap, not a format rule).
pub const MAX_RUNS: usize = 65_536;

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
            Form::NonResident {
                first_vcn,
                last_vcn,
                runs: run_bytes,
                real,
                initialized,
                allocated,
                ..
            } => {
                if first_vcn != 0 {
                    return Err(Error::Unsupported("continuation extent"));
                }
                if attribute.flags().compressed() {
                    return Err(Error::Unsupported("compressed stream"));
                }
                attribute.check_allocation(cluster_size)?;
                let limits = Limits {
                    max_runs: MAX_RUNS,
                    total_clusters: boot.volume_size() / cluster_size,
                };
                let list = runs::decode(run_bytes, 0, limits)?;
                // `last_vcn` all ones is the empty attribute; otherwise the runs cover 0..=last.
                let expected = last_vcn.wrapping_add(1);
                runs::check_allocation(&list, expected)?;
                let covered = expected
                    .checked_mul(cluster_size)
                    .ok_or(Error::Corrupt("stream size overflows"))?;
                if real > covered || allocated > covered {
                    return Err(Error::Corrupt("stream larger than its runs"));
                }
                Ok(Self {
                    data: Data::NonResident(list),
                    size: real,
                    initialized,
                    cluster_size,
                })
            }
        }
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
    /// `$ATTRIBUTE_LIST`.
    pub fn stream(
        &self,
        record: &FileRecord,
        ty: AttrType,
        name: &str,
    ) -> Result<Option<Stream>, Error> {
        find_stream(record, &self.boot, ty, name)
    }

    /// The MFT stream.
    #[must_use]
    pub const fn mft(&self) -> &Stream {
        &self.mft
    }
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
