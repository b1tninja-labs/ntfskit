//! A volume: the boot sector, the `$MFT` stream and a reader for the streams of file records.
//!
//! Everything here is built from the modules below it and from the secondary layouts recorded in
//! `docs/sources.md` (rows `ntfs.mft.bootstrap` and `ntfs.read.stream`). One real Windows volume
//! (512-byte sectors) agreed with them (`docs/sources.md`, "Real-volume check"); 4Kn sectors, the
//! VCN unit of index records smaller than a cluster and a resident compressed flag remain
//! unverified.
//!
//! Choices made here, where the sources are silent:
//!
//! - Record 0 is the `$MFT` record: its location comes from the boot sector (LIBFSNTFS 4), and its
//!   unnamed `$DATA` runs describe the whole MFT. A record 0 that carries an `$ATTRIBUTE_LIST` is
//!   `Unsupported` (the `$MFT` stream is needed to read any extension record).
//! - [`Volume::stream_of`] and [`Volume::stream_of_units`] follow an `$ATTRIBUTE_LIST` (row `ntfs.attrlist`); [`Volume::stream`],
//!   which is given only a record and so cannot name the record's index, still refuses a record
//!   that has one. Only the list's own entries are followed: an extension record's own list is
//!   ignored, and each distinct extension record is read once, so no cycle can loop. At most
//!   [`MAX_EXTENSION_RECORDS`] distinct extension records are loaded per request (those named by
//!   entries for the requested type and name; records for other streams are not counted) and the
//!   list value is at most [`MAX_LIST_BYTES`] bytes. Extension records must be in use and name the base record's
//!   index as their base reference (the base reference's sequence is not compared). Every list
//!   entry naming the requested type and name must find an attribute with that type, name and id
//!   in the record it names (the base record when it names the base's own index), carry the
//!   record's sequence number, and, for a non-resident attribute, start at that attribute's first
//!   VCN. A resident attribute must have exactly one such entry.
//! - Fix-ups use the 512-byte stride ([`fixup::DEFAULT_BLOCK_SIZE`]) whatever the sector size; the
//!   4Kn stride is an open question in `docs/sources.md`.
//! - A stream whose first VCN is not 0 (a continuation extent) and an encrypted stream are
//!   `Unsupported`.
//! - Bytes at or past the initialized size, and bytes in sparse runs, read as zeros. A read past the
//!   real size is an error.
//! - At most [`MAX_RUNS`] runs are decoded per stream.
//!
//! Compressed streams (row `ntfs.read.compressed`; secondary sources only, `docs/sources.md`
//! "Compression"). The compressed flag is `0x0001`; the unit is `2^n` clusters with `n` the
//! non-resident header's compression unit field of the extent that starts at VCN 0. Choices:
//!
//! - `n == 0` on a compressed attribute is `Unsupported`: the source says only that XP writes 0 and
//!   "suggests" 16 clusters, and guessing a unit size would turn a wrong guess into silent garbage.
//!   A unit larger than [`lznt1::MAX_UNIT_SIZE`] bytes (or a shift of 64 or more) is [`Error::Limit`].
//! - The allocation of a compressed stream must be a whole number of units, else `Corrupt`.
//! - Per unit, in VCN order, the unit's clusters must be real clusters first and then sparse ones.
//!   Zero real clusters is a hole (zeros); every cluster real is stored raw; in between it is LZNT1
//!   ([MS-XCA] 2.5) and the real clusters, concatenated, are the compressed bytes (they may be
//!   several runs). A real cluster after a sparse one inside a unit is `Corrupt`.
//! - A chunk header of `0x0000` ends the compressed bytes ([MS-XCA] 2.5.1.2), so a unit whose first
//!   header is `0x0000` is zeros (the sources say implementations differ; this follows the
//!   algorithm document). A chunk running past the unit's real clusters, or decoding past the unit
//!   size, is `Corrupt` (not `Truncated` or `Limit`), because the volume, not the caller, is wrong.
//! - Unit bytes at or past the initialized size read as zeros, as for any stream.
//! - Memory: at most the compressed bytes (under one unit) plus one decoded unit, at most
//!   [`lznt1::MAX_UNIT_SIZE`] each, whatever the length of the read.
//! - [`Stream::extents`] refuses a compressed stream: its bytes are not a map of the volume.
//!
//! `$VOLUME_INFORMATION` and the `$MFTMirr` comparison are described on [`Volume::volume_info`] and
//! [`Volume::mirror_report`].

use alloc::vec;
use alloc::vec::Vec;

use crate::Error;
use crate::attr::{self, AttrType, Attribute, Form};
use crate::attrlist;
use crate::boot::BootSector;
use crate::fixup;
use crate::le::{u8_at, u16_at};
use crate::lznt1;
use crate::record::{FileRecord, FileReference};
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
    /// Clusters per compression unit, for a compressed stream.
    unit_clusters: Option<u64>,
}

/// What a range of a stream is made of (see [`Stream::extents`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtentKind {
    /// Bytes on the volume, starting at byte `lcn_offset` of the source.
    Data {
        /// Byte offset in the source of the first byte of the extent.
        lcn_offset: u64,
    },
    /// Zeros: a sparse run or bytes at or past the initialized size.
    Zero,
    /// Bytes of a resident value, starting at byte `start` of the value.
    Resident {
        /// Byte offset in the resident value.
        start: u64,
    },
}

/// A piece of a requested range: `len` bytes of the stream from stream byte `offset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    /// Stream offset of the first byte.
    pub offset: u64,
    /// Length in bytes; never 0.
    pub len: u64,
    /// Where the bytes come from.
    pub kind: ExtentKind,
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
    /// [`Error::Unsupported`] for an encrypted or continuation-extent attribute or a compressed
    /// one with a unit of 0;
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
                unit_clusters: None,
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
    /// disagree, extents differ in the compressed flag, or a compressed stream is not whole units;
    /// [`Error::Unsupported`] for an encrypted extent or a compression unit of 0; [`Error::Limit`]
    /// past [`MAX_RUNS`] runs in all or for a unit past [`lznt1::MAX_UNIT_SIZE`]; errors of the run
    /// decoder.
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
            compression_unit,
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
            if attribute.flags().compressed() != head.flags().compressed() {
                return Err(Error::Corrupt("extents differ in the compressed flag"));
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
        let unit_clusters = if head.flags().compressed() {
            let clusters = compression_unit_clusters(compression_unit, cluster_size)?;
            if next_vcn % clusters != 0 {
                return Err(Error::Corrupt("compressed stream is not whole units"));
            }
            Some(clusters)
        } else {
            None
        };
        Ok(Self {
            data: Data::NonResident(all),
            size: real,
            initialized,
            cluster_size,
            unit_clusters,
        })
    }

    /// The real size of the stream in bytes.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// The extents that tile `[offset, offset + len)`, in order, without allocating: the iterator
    /// walks the run list lazily and merges neighbours of the same kind (adjacent zero pieces; data
    /// pieces that are contiguous on the volume), so a hole of any size is one extent. Bytes in
    /// sparse runs and at or past the initialized size are [`ExtentKind::Zero`].
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when the range reaches past [`size`](Self::size) (or overflows);
    /// [`Error::Unsupported`] for a compressed stream. The iterator yields [`Error::Corrupt`] when a
    /// cluster inside the size has no run, and ends after an error.
    pub fn extents(&self, offset: u64, len: u64) -> Result<Extents<'_>, Error> {
        let end = offset
            .checked_add(len)
            .ok_or(Error::Invalid("read range overflows"))?;
        if end > self.size {
            return Err(Error::Invalid("read past the end of the stream"));
        }
        if self.unit_clusters.is_some() {
            return Err(Error::Unsupported("compressed stream has no byte extents"));
        }
        Ok(Extents {
            stream: self,
            pos: offset,
            end,
            pending: None,
        })
    }

    /// Fill `buf` with the bytes at `offset`.
    ///
    /// An uncompressed stream is read through [`extents`](Self::extents); see the module
    /// documentation for how compressed units are decoded.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when the range reaches past [`size`](Self::size); [`Error::Corrupt`] when a
    /// cluster inside the size has no run or a compressed unit is malformed; errors of the source.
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
        if let (Some(unit_clusters), Data::NonResident(list)) = (self.unit_clusters, &self.data) {
            return self.read_compressed(list, unit_clusters, source, offset, buf);
        }
        let mut done = 0usize;
        for item in self.extents(offset, buf.len() as u64)? {
            let extent = item?;
            let len = usize::try_from(extent.len).map_err(|_| Error::Limit("read length"))?;
            let out = buf.get_mut(done..done + len).ok_or(Error::Truncated)?;
            match extent.kind {
                ExtentKind::Zero => out.fill(0),
                ExtentKind::Data { lcn_offset } => source.read_at(lcn_offset, out)?,
                ExtentKind::Resident { start } => {
                    let Data::Resident(bytes) = &self.data else {
                        return Err(Error::Corrupt("resident extent of a non-resident stream"));
                    };
                    let start = usize::try_from(start).map_err(|_| Error::Truncated)?;
                    out.copy_from_slice(bytes.get(start..start + len).ok_or(Error::Truncated)?);
                }
            }
            done += len;
        }
        Ok(())
    }

    /// One piece of a non-resident range, ending at a run boundary or the initialized size.
    fn step(&self, list: &[Run], pos: u64, end: u64) -> Result<Extent, Error> {
        let vcn = pos / self.cluster_size;
        let within = pos % self.cluster_size;
        let (lcn, remaining) =
            runs::lookup(list, vcn).ok_or(Error::Corrupt("cluster without a run"))?;
        let run_bytes = remaining
            .checked_mul(self.cluster_size)
            .and_then(|b| b.checked_sub(within))
            .ok_or(Error::Corrupt("run length overflows"))?;
        let mut take = (end - pos).min(run_bytes);
        // Bytes at or past the initialized size read as zeros, so a piece never straddles it.
        let kind = match lcn {
            Some(lcn) if pos < self.initialized => {
                take = take.min(self.initialized - pos);
                let lcn_offset = lcn
                    .checked_mul(self.cluster_size)
                    .and_then(|b| b.checked_add(within))
                    .ok_or(Error::Corrupt("cluster offset overflows"))?;
                ExtentKind::Data { lcn_offset }
            }
            _ => ExtentKind::Zero,
        };
        Ok(Extent {
            offset: pos,
            len: take,
            kind,
        })
    }

    /// Read bytes that must all be real clusters (no sparse run), from stream offset `pos`.
    fn read_real<S: ByteSource + ?Sized>(
        &self,
        list: &[Run],
        source: &S,
        pos: u64,
        out: &mut [u8],
    ) -> Result<(), Error> {
        let mut done = 0usize;
        let mut pos = pos;
        while done < out.len() {
            let vcn = pos / self.cluster_size;
            let within = pos % self.cluster_size;
            let (lcn, remaining) =
                runs::lookup(list, vcn).ok_or(Error::Corrupt("cluster without a run"))?;
            let lcn = lcn.ok_or(Error::Corrupt("sparse cluster inside stored bytes"))?;
            let run_bytes = remaining
                .checked_mul(self.cluster_size)
                .and_then(|b| b.checked_sub(within))
                .ok_or(Error::Corrupt("run length overflows"))?;
            let take = ((out.len() - done) as u64).min(run_bytes);
            let take_len = usize::try_from(take).map_err(|_| Error::Limit("read length"))?;
            let at = lcn
                .checked_mul(self.cluster_size)
                .and_then(|b| b.checked_add(within))
                .ok_or(Error::Corrupt("cluster offset overflows"))?;
            let part = out.get_mut(done..done + take_len).ok_or(Error::Truncated)?;
            source.read_at(at, part)?;
            done += take_len;
            pos += take;
        }
        Ok(())
    }

    /// Count the real clusters at the head of the unit starting at `first_vcn` (the rest of the
    /// unit must be sparse).
    fn unit_real_clusters(list: &[Run], first_vcn: u64, unit_clusters: u64) -> Result<u64, Error> {
        let end = first_vcn
            .checked_add(unit_clusters)
            .ok_or(Error::Corrupt("unit VCN overflows"))?;
        let (mut vcn, mut real, mut sparse_seen) = (first_vcn, 0u64, false);
        while vcn < end {
            let (lcn, remaining) =
                runs::lookup(list, vcn).ok_or(Error::Corrupt("cluster without a run"))?;
            let n = remaining.min(end - vcn);
            if lcn.is_some() {
                if sparse_seen {
                    return Err(Error::Corrupt("real cluster after a sparse one in a unit"));
                }
                real += n;
            } else {
                sparse_seen = true;
            }
            vcn += n;
        }
        Ok(real)
    }

    fn read_compressed<S: ByteSource + ?Sized>(
        &self,
        list: &[Run],
        unit_clusters: u64,
        source: &S,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<(), Error> {
        // `from_extents` checked `unit_clusters * cluster_size` against `lznt1::MAX_UNIT_SIZE`.
        let unit_bytes = unit_clusters * self.cluster_size;
        let unit_size = usize::try_from(unit_bytes).map_err(|_| Error::Limit("unit size"))?;
        let mut done = 0usize;
        let mut pos = offset;
        while done < buf.len() {
            let unit = pos / unit_bytes;
            let within = pos % unit_bytes;
            let want = (buf.len() - done) as u64;
            let take = want.min(unit_bytes - within);
            let take_len = usize::try_from(take).map_err(|_| Error::Limit("read length"))?;
            let out = buf.get_mut(done..done + take_len).ok_or(Error::Truncated)?;
            // Bytes at or past the initialized size are zeros; only the first `valid` are content.
            let valid = usize::try_from(self.initialized.saturating_sub(pos).min(take))
                .map_err(|_| Error::Limit("read length"))?;
            let real = Self::unit_real_clusters(list, unit * unit_clusters, unit_clusters)?;
            if valid == 0 || real == 0 {
                out.fill(0);
            } else if real == unit_clusters {
                self.read_real(list, source, pos, &mut out[..valid])?;
                out[valid..].fill(0);
            } else {
                let stored = usize::try_from(real * self.cluster_size)
                    .map_err(|_| Error::Limit("unit size"))?;
                let mut packed = vec![0u8; stored];
                self.read_real(list, source, unit * unit_bytes, &mut packed)?;
                let plain = lznt1::decompress_unit(&packed, unit_size).map_err(|e| match e {
                    Error::Truncated => Error::Corrupt("compressed chunk runs past the unit"),
                    Error::Limit("lznt1 output") => {
                        Error::Corrupt("compressed unit decodes past the unit size")
                    }
                    other => other,
                })?;
                let from = usize::try_from(within).map_err(|_| Error::Limit("unit size"))?;
                out[..valid].copy_from_slice(&plain[from..from + valid]);
                out[valid..].fill(0);
            }
            done += take_len;
            pos += take;
        }
        Ok(())
    }
}

/// The clusters of one compression unit: `2^n` for the header field `n`.
fn compression_unit_clusters(n: u16, cluster_size: u64) -> Result<u64, Error> {
    if n == 0 {
        return Err(Error::Unsupported("compression unit of 0"));
    }
    let clusters = 1u64
        .checked_shl(u32::from(n))
        .ok_or(Error::Limit("compression unit size"))?;
    let bytes = clusters
        .checked_mul(cluster_size)
        .ok_or(Error::Limit("compression unit size"))?;
    if bytes > lznt1::MAX_UNIT_SIZE as u64 {
        return Err(Error::Limit("compression unit size"));
    }
    Ok(clusters)
}

/// The iterator returned by [`Stream::extents`].
#[derive(Debug)]
pub struct Extents<'a> {
    stream: &'a Stream,
    pos: u64,
    end: u64,
    pending: Option<Result<Extent, Error>>,
}

impl Extents<'_> {
    fn raw_step(&mut self) -> Option<Result<Extent, Error>> {
        if self.pos >= self.end {
            return None;
        }
        let piece = match &self.stream.data {
            Data::Resident(_) => Ok(Extent {
                offset: self.pos,
                len: self.end - self.pos,
                kind: ExtentKind::Resident { start: self.pos },
            }),
            Data::NonResident(list) => self.stream.step(list, self.pos, self.end),
        };
        match &piece {
            Ok(extent) => self.pos += extent.len,
            Err(_) => self.pos = self.end,
        }
        Some(piece)
    }
}

impl Iterator for Extents<'_> {
    type Item = Result<Extent, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut current = match self.pending.take() {
            Some(item) => item,
            None => self.raw_step()?,
        };
        while let Ok(extent) = &mut current {
            match self.raw_step() {
                Some(Ok(next)) if merges(extent, &next) => extent.len += next.len,
                other => {
                    self.pending = other;
                    break;
                }
            }
        }
        Some(current)
    }
}

/// Whether `next` continues `extent` without a visible seam.
fn merges(extent: &Extent, next: &Extent) -> bool {
    match (extent.kind, next.kind) {
        (ExtentKind::Zero, ExtentKind::Zero) => true,
        (ExtentKind::Data { lcn_offset }, ExtentKind::Data { lcn_offset: n }) => {
            lcn_offset.checked_add(extent.len) == Some(n)
        }
        _ => false,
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
        let mft = find_stream(&record, &boot, AttrType::Data, &[])?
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
    /// `$ATTRIBUTE_LIST` (use [`stream_of`](Self::stream_of), which knows the record's index);
    /// [`Error::Invalid`] when the record is not in use.
    pub fn stream(
        &self,
        record: &FileRecord,
        ty: AttrType,
        name: &str,
    ) -> Result<Option<Stream>, Error> {
        if !record.in_use() {
            return Err(Error::Invalid("record not in use"));
        }
        find_stream(record, &self.boot, ty, &units(name))
    }

    /// The stream of type `ty` and `name` in record number `index`, following the record's
    /// `$ATTRIBUTE_LIST` into extension records when it has one, so a stream whose extents spill
    /// out of the base record is assembled (see the module documentation for the rules).
    ///
    /// Asking for the `$ATTRIBUTE_LIST` itself returns the list's own stream.
    ///
    /// `name` is matched **case-sensitively**, unit for unit. NTFS compares stream names
    /// case-insensitively (unverified; no `$UpCase` is consulted here), so `"ADS"` does not find
    /// a stream stored as `"ads"`. A stored name with an unpaired surrogate has no `&str` form;
    /// use [`stream_of_units`](Self::stream_of_units) for it.
    ///
    /// # Errors
    ///
    /// Errors of [`read_record`](Self::read_record), of the attributes and of the stream;
    /// [`Error::Invalid`] when the record is not in use or is an extension record (its base
    /// reference is not 0: ask for the base record, whose list names the extension);
    /// [`Error::Corrupt`] when an extension record is not in use, names another base record, or
    /// lacks the attribute its list entry describes, or when the extents are not contiguous;
    /// [`Error::Invalid`] for an entry whose sequence number is stale; [`Error::Limit`] past
    /// [`MAX_EXTENSION_RECORDS`], [`MAX_LIST_BYTES`] or the entry cap of
    /// [`attrlist::MAX_ENTRIES`].
    pub fn stream_of(&self, index: u64, ty: AttrType, name: &str) -> Result<Option<Stream>, Error> {
        self.stream_of_units(index, ty, &units(name))
    }

    /// As [`stream_of`](Self::stream_of), with the name given as UTF-16 code units, so a stored
    /// name that is not valid UTF-16 (an unpaired surrogate) can be opened. The units are compared
    /// one for one with the stored name, with no decoding, replacement or case folding; an empty
    /// slice names the unnamed stream.
    ///
    /// # Errors
    ///
    /// As [`stream_of`](Self::stream_of).
    pub fn stream_of_units(
        &self,
        index: u64,
        ty: AttrType,
        name: &[u16],
    ) -> Result<Option<Stream>, Error> {
        let record = self.read_record(index)?;
        self.stream_in(&record, index, ty, name)
    }

    /// As [`stream_of`](Self::stream_of), for a record named by a [`FileReference`]: the record is
    /// read and the reference's sequence number checked against it first, so a reference to a
    /// reused record is refused instead of read.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] (`"stale file reference"`) when the sequence number differs; the errors
    /// of [`stream_of`](Self::stream_of).
    pub fn stream_of_ref(
        &self,
        reference: FileReference,
        ty: AttrType,
        name: &str,
    ) -> Result<Option<Stream>, Error> {
        let index = reference.index();
        let record = self.read_record(index)?;
        reference.check_against(&record)?;
        self.stream_in(&record, index, ty, &units(name))
    }

    pub(crate) fn stream_in(
        &self,
        record: &FileRecord,
        index: u64,
        ty: AttrType,
        name: &[u16],
    ) -> Result<Option<Stream>, Error> {
        if !record.in_use() {
            return Err(Error::Invalid("record not in use"));
        }
        if record.base_reference().index() != 0 {
            return Err(Error::Invalid("not a base record"));
        }
        match find_list(record)? {
            None => find_stream(record, &self.boot, ty, name),
            Some(list) if ty == AttrType::AttributeList => {
                Stream::from_attribute(&list, &self.boot).map(Some)
            }
            Some(list) => self.stream_via_list(record, index, &list, ty, name),
        }
    }

    fn stream_via_list(
        &self,
        base: &FileRecord,
        index: u64,
        list: &Attribute<'_>,
        ty: AttrType,
        name: &[u16],
    ) -> Result<Option<Stream>, Error> {
        let value = self.list_value(list)?;
        let mut wanted = Vec::new();
        let mut distinct: Vec<u64> = Vec::new();
        for item in attrlist::walk(&value) {
            let entry = item?;
            if entry.type_code() == ty.code() && entry.name().units().eq(name.iter().copied()) {
                // Only the records that hold the requested stream count against the cap: a file
                // with many records for other streams still serves a small one.
                let at = entry.reference().index();
                if at != index && !distinct.contains(&at) {
                    if distinct.len() >= MAX_EXTENSION_RECORDS {
                        return Err(Error::Limit("extension records"));
                    }
                    distinct.push(at);
                }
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

    /// Whether the file whose base record is `record` has an attribute of type `ty`: one in the
    /// record itself, or an entry of that type in its `$ATTRIBUTE_LIST`. An entry's type field
    /// (offset 0) is that of the attribute it describes, so no extension record is read, and the
    /// entry's reference, id and sequence number are not checked. The whole list is walked, so a
    /// malformed one is an error even when a matching entry precedes the fault. The list is not
    /// consulted when the record itself holds such an attribute.
    pub(crate) fn has_attribute(&self, record: &FileRecord, ty: AttrType) -> Result<bool, Error> {
        for item in attr::walk(record.attributes_region()) {
            if item?.attr_type() == ty {
                return Ok(true);
            }
        }
        let Some(list) = find_list(record)? else {
            return Ok(false);
        };
        let value = self.list_value(&list)?;
        let mut found = false;
        for entry in attrlist::walk(&value) {
            found |= entry?.type_code() == ty.code();
        }
        Ok(found)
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

    /// Compare the first [`MIRROR_RECORDS`] records of `$MFT` (or as many as the MFT holds) with
    /// the copy at the boot sector's mirror cluster, after fix-ups. Never an error: whatever goes
    /// wrong for a record is that record's [`MirrorState`], so a damaged mirror is a finding and
    /// not a failure to open. The mirror is read straight from the source, as a contiguous run of
    /// records at [`BootSector::mft_mirror_offset`] (the mirror has no record of its own that is
    /// consulted); nothing is written or repaired.
    #[must_use]
    pub fn mirror_report(&self) -> MirrorReport {
        let record_size = u64::from(self.boot.mft_record_size());
        let held = self.mft.size().checked_div(record_size).unwrap_or(0);
        let count = held.min(MIRROR_RECORDS);
        let mut states = Vec::new();
        for index in 0..count {
            states.push(self.compare_mirror_record(index, record_size));
        }
        MirrorReport { states }
    }

    fn compare_mirror_record(&self, index: u64, record_size: u64) -> MirrorState {
        let Ok(size) = usize::try_from(record_size) else {
            return MirrorState::MftUnreadable(Error::Limit("record"));
        };
        let mut raw = vec![0u8; size];
        let mft = self
            .mft
            .read_at(&self.source, index * record_size, &mut raw)
            .and_then(|()| FileRecord::parse(&raw, fixup::DEFAULT_BLOCK_SIZE));
        let mft = match mft {
            Ok(record) => record,
            Err(e) => return MirrorState::MftUnreadable(e),
        };
        let at = self
            .boot
            .mft_mirror_offset()
            .checked_add(index * record_size);
        let mirror = at
            .ok_or(Error::Invalid("mirror offset overflows"))
            .and_then(|at| {
                self.source.read_at(at, &mut raw)?;
                FileRecord::parse(&raw, fixup::DEFAULT_BLOCK_SIZE)
            });
        match mirror {
            Ok(copy) if without_usa(&copy) == without_usa(&mft) => MirrorState::Same,
            Ok(_) => MirrorState::Differs,
            Err(e) => MirrorState::MirrorUnreadable(e),
        }
    }

    /// The `$VOLUME_INFORMATION` (type `0x70`) of record [`VOLUME_RECORD`] (`$Volume`). Report only:
    /// nothing is replayed or repaired, whatever the flags say.
    ///
    /// # Errors
    ///
    /// Errors of [`read_record`](Self::read_record); [`Error::Corrupt`] when the record is not in
    /// use, has no such attribute or its value is under 12 bytes; [`Error::Unsupported`] when the
    /// attribute is non-resident.
    pub fn volume_info(&self) -> Result<VolumeInfo, Error> {
        let record = self.read_record(VOLUME_RECORD)?;
        if !record.in_use() {
            return Err(Error::Corrupt("$Volume record is not in use"));
        }
        for item in attr::walk(record.attributes_region()) {
            let attribute = item?;
            if attribute.attr_type() != AttrType::VolumeInformation {
                continue;
            }
            let Form::Resident { value, .. } = attribute.form() else {
                return Err(Error::Unsupported("non-resident $VOLUME_INFORMATION"));
            };
            let major =
                u8_at(value, 8).map_err(|_| Error::Corrupt("$VOLUME_INFORMATION is short"))?;
            let minor =
                u8_at(value, 9).map_err(|_| Error::Corrupt("$VOLUME_INFORMATION is short"))?;
            let flags =
                u16_at(value, 10).map_err(|_| Error::Corrupt("$VOLUME_INFORMATION is short"))?;
            return Ok(VolumeInfo {
                major,
                minor,
                flags: VolumeFlags(flags),
            });
        }
        Err(Error::Corrupt("$Volume has no $VOLUME_INFORMATION"))
    }

    /// The volume flags of [`volume_info`](Self::volume_info).
    ///
    /// # Errors
    ///
    /// As [`volume_info`](Self::volume_info).
    pub fn volume_flags(&self) -> Result<VolumeFlags, Error> {
        self.volume_info().map(|info| info.flags)
    }

    /// Whether the dirty flag (`0x0001`) is set. The crate never replays `$LogFile`; a caller that
    /// wants a consistent view of a dirty volume must repair it elsewhere.
    ///
    /// # Errors
    ///
    /// As [`volume_info`](Self::volume_info).
    pub fn is_dirty(&self) -> Result<bool, Error> {
        self.volume_flags().map(VolumeFlags::dirty)
    }
}

/// The fixed-up record with its update sequence array (offset and count from the header, already
/// validated by `FileRecord::parse`) zeroed: the sequence number is a property of the write, not of
/// the record's content, so two copies written with different numbers still compare equal.
fn without_usa(record: &FileRecord) -> Vec<u8> {
    let mut bytes = record.bytes().to_vec();
    let at = bytes
        .get(4..6)
        .map_or(0, |b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    let count = bytes
        .get(6..8)
        .map_or(0, |b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    if let Some(array) = bytes.get_mut(at..at + 2 * count) {
        array.fill(0);
    }
    bytes
}

/// Records compared by [`Volume::mirror_report`] (the mirror holds the first four records; secondary
/// sources only, see `docs/sources.md`).
pub const MIRROR_RECORDS: u64 = 4;

/// The record number of `$Volume` (secondary sources only, `docs/sources.md` "System file record
/// numbers").
pub const VOLUME_RECORD: u64 = 3;

/// What comparing one record of `$MFT` with its mirror found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MirrorState {
    /// Equal after fix-ups.
    Same,
    /// Both parse and differ.
    Differs,
    /// The `$MFT` record could not be read or parsed.
    MftUnreadable(Error),
    /// The mirror record could not be read or parsed (a zeroed or missing mirror lands here).
    MirrorUnreadable(Error),
}

/// The result of [`Volume::mirror_report`]: one state per compared record, in record order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirrorReport {
    states: Vec<MirrorState>,
}

impl MirrorReport {
    /// The state of each compared record.
    #[must_use]
    pub fn states(&self) -> &[MirrorState] {
        &self.states
    }

    /// Whether any record is [`MirrorState::Differs`]: both copies parsed and are not equal. A
    /// record that could not be read or parsed ([`MirrorState::MftUnreadable`],
    /// [`MirrorState::MirrorUnreadable`]) is **not** a difference: it is reported in
    /// [`states`](Self::states) only, because a mirror region too small for every record (the
    /// boot sector proves room for one) or a missing mirror says nothing about the two copies.
    /// Callers that treat an unreadable mirror as a finding read `states`. An empty report (an MFT
    /// of no whole record) is not a difference.
    ///
    /// The comparison is of the fixed-up record bytes with the update sequence array masked, so
    /// the log sequence number and the slack bytes count: two copies that differ only there
    /// differ.
    #[must_use]
    pub fn differs(&self) -> bool {
        self.states.contains(&MirrorState::Differs)
    }
}

/// The flag bits of `$VOLUME_INFORMATION` (secondary source, marked unverified there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeFlags(pub u16);

impl VolumeFlags {
    /// The raw field.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// `0x0001`: the volume is dirty.
    #[must_use]
    pub const fn dirty(self) -> bool {
        self.0 & 0x0001 != 0
    }

    /// `0x4000`: chkdsk is underway.
    #[must_use]
    pub const fn chkdsk_underway(self) -> bool {
        self.0 & 0x4000 != 0
    }

    /// `0x8000`: modified by chkdsk.
    #[must_use]
    pub const fn modified_by_chkdsk(self) -> bool {
        self.0 & 0x8000 != 0
    }
}

/// The version and flags of `$VOLUME_INFORMATION` (12 bytes: 8 unknown, major, minor, flags).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeInfo {
    /// Major NTFS version (offset 8).
    pub major: u8,
    /// Minor NTFS version (offset 9).
    pub minor: u8,
    /// The flags (offset 10).
    pub flags: VolumeFlags,
}

/// The UTF-16 code units of `name`.
fn units(name: &str) -> Vec<u16> {
    name.encode_utf16().collect()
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
    name: &[u16],
) -> Result<Option<Stream>, Error> {
    let mut found = None;
    for item in attr::walk(record.attributes_region()) {
        let attribute = item?;
        if attribute.attr_type() == AttrType::AttributeList {
            return Err(Error::Unsupported("attribute list (extension records)"));
        }
        if found.is_none()
            && attribute.attr_type() == ty
            && attribute.name().units().eq(name.iter().copied())
        {
            found = Some(Stream::from_attribute(&attribute, boot)?);
        }
    }
    Ok(found)
}
