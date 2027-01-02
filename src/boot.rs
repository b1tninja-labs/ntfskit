//! The boot sector (rows `ntfs.boot.bpb` and `ntfs.boot.recordsize`).
//!
//! Layout source: `docs/sources.md`, section "Boot sector" (secondary documents LIBFSNTFS 4 and
//! FLATCAP `files/boot.html`). **No normative specification of this structure exists.** One real
//! volume (512-byte sectors) agreed with the layout (`docs/sources.md`, "Real-volume check").
//! MS-FSCC 2.3.22 names the quantities only.
//!
//! The 512 bytes, little-endian assumed:
//!
//! | Offset | Size | Field | Treatment |
//! |---|---|---|---|
//! | 0 | 3 | jump | ignored (whether `EB 52 90` is required is unverified) |
//! | 3 | 8 | OEM id `"NTFS    "` | **required**, exact |
//! | 11 | 2 | bytes per sector | power of two, 256 to 4,096 (the values LIBFSNTFS lists) |
//! | 13 | 1 | sectors per cluster | power of two, 1 to 128 |
//! | 14..21, 22..24, 28..40 | | BPB fields documented as zero or unused | ignored (which ones Windows enforces is unverified) |
//! | 21 | 1 | media descriptor | ignored |
//! | 40 | 8 | total sectors | non-zero; the volume must hold that many |
//! | 48 | 8 | MFT cluster number | non-zero, inside the volume |
//! | 56 | 8 | MFT mirror cluster number | non-zero, inside the volume |
//! | 64 | 1 | MFT record size byte | see below |
//! | 68 | 1 | index record size byte | see below |
//! | 72 | 8 | volume serial | kept as is |
//! | 510 | 2 | `0x55 0xAA` | **required** |
//!
//! # Record size byte
//!
//! `0..=127` counts clusters; `128..=255`, read as a signed byte `-n`, means `2^n` bytes (FLATCAP's
//! example: `0xF6` is 1,024). LIBFSNTFS gives the field one byte, FLATCAP four; only the low byte
//! is read here, and bytes 65 to 67 and 69 to 71 are ignored (the two agree on normal volumes).
//! Choices where the sources are silent: the resulting size must be a power of two, at least
//! [`MIN_RECORD_SIZE`] (512, the fix-up block of `docs/sources.md`) and at most
//! [`MAX_RECORD_SIZE`] (64 KiB, a cap of this crate). **The volume's value wins over MS-FSCC 1.1's
//! "always 1,024 bytes"**: a 4,096-byte record is accepted.
//!
//! # Choices
//!
//! - A sectors-per-cluster byte above 128 is refused. Newer Windows is believed to encode large
//!   clusters differently there, but no source read says so.
//! - Cluster number 0 is refused for the MFT and its mirror: cluster 0 holds this sector.
//! - The MFT (and the mirror) must have room for one record. The mirror is meant to hold four
//!   (FSCC 5.3), but a short mirror is not fatal elsewhere in the plan, so one is demanded.
//! - `total_sectors` excludes the backup boot sector that real volumes keep after it, so a
//!   source may be longer than `total_sectors * bytes_per_sector`, never shorter.

use crate::le::{array_at, u8_at, u16_at, u64_at};
use crate::{ByteSource, Error};

/// Size of the boot sector region read: 512 bytes.
pub const BOOT_SECTOR_SIZE: usize = 512;

/// Smallest file record or index record size accepted: 512 bytes.
pub const MIN_RECORD_SIZE: u32 = 512;

/// Largest file record or index record size accepted: 64 KiB (a cap of this crate).
pub const MAX_RECORD_SIZE: u32 = 64 * 1024;

/// A decoded and validated boot sector.
///
/// Every field was checked when the value was built, so the accessors are infallible and the
/// byte offsets they return cannot overflow `u64`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootSector {
    bytes_per_sector: u16,
    sectors_per_cluster: u8,
    total_sectors: u64,
    mft_lcn: u64,
    mft_mirror_lcn: u64,
    mft_record_size: u32,
    index_record_size: u32,
    serial: u64,
    volume_size: u64,
    mft_offset: u64,
    mft_mirror_offset: u64,
}

impl BootSector {
    /// Decode and validate the boot sector held in the first 512 bytes of `bytes`.
    ///
    /// Checks the signatures, the geometry, the record sizes, and that the MFT and its mirror lie
    /// inside the `total_sectors` the sector itself declares. It cannot know the real length of
    /// the volume; [`read`](Self::read) does.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] when `bytes` is shorter than 512; [`Error::Invalid`] for a wrong
    /// signature, geometry or record size; [`Error::Limit`] for a record size over the cap;
    /// [`Error::Corrupt`] when the MFT or mirror lies outside the declared volume.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() < BOOT_SECTOR_SIZE {
            return Err(Error::Truncated);
        }
        if array_at::<8>(bytes, 3)? != *b"NTFS    " {
            return Err(Error::Invalid("boot sector OEM id"));
        }
        if array_at::<2>(bytes, 510)? != [0x55, 0xAA] {
            return Err(Error::Invalid("boot sector signature"));
        }

        let bytes_per_sector = u16_at(bytes, 11)?;
        if !(256..=4096).contains(&bytes_per_sector) || !bytes_per_sector.is_power_of_two() {
            return Err(Error::Invalid("bytes per sector"));
        }
        let sectors_per_cluster = u8_at(bytes, 13)?;
        // A power of two in a byte is at most 128, so no separate upper bound is needed.
        if !sectors_per_cluster.is_power_of_two() {
            return Err(Error::Invalid("sectors per cluster"));
        }
        // At most 4,096 * 128, which fits u32.
        let cluster_size = u32::from(bytes_per_sector) * u32::from(sectors_per_cluster);

        let total_sectors = u64_at(bytes, 40)?;
        if total_sectors == 0 {
            return Err(Error::Invalid("total sectors"));
        }
        let volume_size = total_sectors
            .checked_mul(u64::from(bytes_per_sector))
            .ok_or(Error::Invalid("total sectors"))?;

        let mft_lcn = u64_at(bytes, 48)?;
        let mft_mirror_lcn = u64_at(bytes, 56)?;
        if mft_lcn == 0 || mft_mirror_lcn == 0 {
            return Err(Error::Invalid("MFT cluster number"));
        }

        let mft_record_size = record_size(u8_at(bytes, 64)?, cluster_size)?;
        let index_record_size = record_size(u8_at(bytes, 68)?, cluster_size)?;
        let serial = u64_at(bytes, 72)?;

        let mft_offset = place(mft_lcn, cluster_size, mft_record_size, volume_size)?;
        let mft_mirror_offset = place(mft_mirror_lcn, cluster_size, mft_record_size, volume_size)?;

        Ok(Self {
            bytes_per_sector,
            sectors_per_cluster,
            total_sectors,
            mft_lcn,
            mft_mirror_lcn,
            mft_record_size,
            index_record_size,
            serial,
            volume_size,
            mft_offset,
            mft_mirror_offset,
        })
    }

    /// Read offset 0 of `source`, decode it with [`parse`](Self::parse), and check that the
    /// source holds at least `total_sectors * bytes_per_sector` bytes.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] when the source is shorter than 512 bytes or than the declared
    /// volume; [`Error::Source`] when it cannot deliver bytes it holds; otherwise as
    /// [`parse`](Self::parse).
    pub fn read<S: ByteSource + ?Sized>(source: &S) -> Result<Self, Error> {
        let mut sector = [0u8; BOOT_SECTOR_SIZE];
        source.read_at(0, &mut sector)?;
        let boot = Self::parse(&sector)?;
        if boot.volume_size > source.len() {
            return Err(Error::Truncated);
        }
        Ok(boot)
    }

    /// Bytes per sector: a power of two from 256 to 4,096.
    #[must_use]
    pub const fn bytes_per_sector(&self) -> u16 {
        self.bytes_per_sector
    }

    /// Sectors per cluster: a power of two from 1 to 128.
    #[must_use]
    pub const fn sectors_per_cluster(&self) -> u8 {
        self.sectors_per_cluster
    }

    /// Bytes per cluster.
    #[must_use]
    pub const fn cluster_size(&self) -> u32 {
        // At most 4,096 * 128, so the product fits; the operands were range checked in `parse`.
        self.bytes_per_sector as u32 * self.sectors_per_cluster as u32
    }

    /// Total sectors the boot sector declares (non-zero).
    #[must_use]
    pub const fn total_sectors(&self) -> u64 {
        self.total_sectors
    }

    /// The volume size the boot sector declares, in bytes: `total_sectors * bytes_per_sector`.
    #[must_use]
    pub const fn volume_size(&self) -> u64 {
        self.volume_size
    }

    /// Logical cluster number of the first MFT record.
    #[must_use]
    pub const fn mft_lcn(&self) -> u64 {
        self.mft_lcn
    }

    /// Logical cluster number of the MFT mirror.
    #[must_use]
    pub const fn mft_mirror_lcn(&self) -> u64 {
        self.mft_mirror_lcn
    }

    /// Byte offset of the first MFT record, with room for one record proven inside the volume.
    #[must_use]
    pub const fn mft_offset(&self) -> u64 {
        self.mft_offset
    }

    /// Byte offset of the MFT mirror, with room for one record proven inside the volume.
    #[must_use]
    pub const fn mft_mirror_offset(&self) -> u64 {
        self.mft_mirror_offset
    }

    /// Bytes per file record: a power of two from [`MIN_RECORD_SIZE`] to [`MAX_RECORD_SIZE`].
    #[must_use]
    pub const fn mft_record_size(&self) -> u32 {
        self.mft_record_size
    }

    /// Bytes per index record, under the same rules as [`mft_record_size`](Self::mft_record_size).
    #[must_use]
    pub const fn index_record_size(&self) -> u32 {
        self.index_record_size
    }

    /// The volume serial number, as stored.
    #[must_use]
    pub const fn serial(&self) -> u64 {
        self.serial
    }
}

/// Decode a record size byte against the cluster size (see the module documentation).
fn record_size(byte: u8, cluster_size: u32) -> Result<u32, Error> {
    let size = if byte <= 127 {
        if byte == 0 {
            return Err(Error::Invalid("record size"));
        }
        u32::from(byte)
            .checked_mul(cluster_size)
            .ok_or(Error::Limit("record size"))?
    } else {
        // Signed -n, n in 1..=128; the size is 2^n bytes.
        let n = i8::from_le_bytes([byte]).unsigned_abs();
        if n > 16 {
            return Err(Error::Limit("record size"));
        }
        1u32 << n
    };
    if size > MAX_RECORD_SIZE {
        return Err(Error::Limit("record size"));
    }
    if size < MIN_RECORD_SIZE || !size.is_power_of_two() {
        return Err(Error::Invalid("record size"));
    }
    Ok(size)
}

/// The byte offset of cluster `lcn`, proven to leave room for `len` bytes inside `volume_size`.
fn place(lcn: u64, cluster_size: u32, len: u32, volume_size: u64) -> Result<u64, Error> {
    let offset = lcn
        .checked_mul(u64::from(cluster_size))
        .ok_or(Error::Corrupt("MFT outside the volume"))?;
    let end = offset
        .checked_add(u64::from(len))
        .ok_or(Error::Corrupt("MFT outside the volume"))?;
    if end > volume_size {
        return Err(Error::Corrupt("MFT outside the volume"));
    }
    Ok(offset)
}
