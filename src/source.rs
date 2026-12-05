//! The caller-supplied byte source: the only way bytes enter the crate.
//!
//! One source is one NTFS volume (a partition, never a disk). Reads are exact: the whole buffer
//! is filled or an error is returned. The trait has the same shape as `vhdkit`'s; whether the
//! trait lives in `diskkit` instead is an open owner decision (`diskkit/PLAN.md`, decision 1).

use crate::Error;

/// Random-access, read-only bytes of one volume.
pub trait ByteSource {
    /// The length of the volume in bytes.
    fn len(&self) -> u64;

    /// Whether the volume is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Fill `buf` with the bytes starting at `offset`.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] when `offset + buf.len()` is past [`len`](Self::len) or overflows;
    /// [`Error::Source`] when the source holds the bytes but cannot deliver them.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error>;
}

impl ByteSource for [u8] {
    fn len(&self) -> u64 {
        self.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(Error::Truncated)?;
        if end > ByteSource::len(self) {
            return Err(Error::Truncated);
        }
        let start = usize::try_from(offset).map_err(|_| Error::Truncated)?;
        let end = usize::try_from(end).map_err(|_| Error::Truncated)?;
        buf.copy_from_slice(&self[start..end]);
        Ok(())
    }
}

impl<T: ByteSource + ?Sized> ByteSource for &T {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        (**self).read_at(offset, buf)
    }
}
