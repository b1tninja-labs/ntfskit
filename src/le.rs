//! Bounds-checked little-endian reads from a byte slice.
//!
//! The byte order is the one the secondary documents imply (`docs/sources.md`); a real volume has
//! not yet confirmed it. Every function returns [`Error::Truncated`] instead of panicking.

use crate::Error;

/// The `N` bytes at `off`, or [`Error::Truncated`].
///
/// # Errors
///
/// [`Error::Truncated`] when the range is outside `buf` or overflows.
pub fn array_at<const N: usize>(buf: &[u8], off: usize) -> Result<[u8; N], Error> {
    let end = off.checked_add(N).ok_or(Error::Truncated)?;
    let slice = buf.get(off..end).ok_or(Error::Truncated)?;
    let mut out = [0u8; N];
    out.copy_from_slice(slice);
    Ok(out)
}

/// A `u8` at `off`.
///
/// # Errors
///
/// [`Error::Truncated`] when `off` is outside `buf`.
pub fn u8_at(buf: &[u8], off: usize) -> Result<u8, Error> {
    buf.get(off).copied().ok_or(Error::Truncated)
}

/// A little-endian `u16` at `off`.
///
/// # Errors
///
/// [`Error::Truncated`] when the range is outside `buf`.
pub fn u16_at(buf: &[u8], off: usize) -> Result<u16, Error> {
    array_at(buf, off).map(u16::from_le_bytes)
}

/// A little-endian `u32` at `off`.
///
/// # Errors
///
/// [`Error::Truncated`] when the range is outside `buf`.
pub fn u32_at(buf: &[u8], off: usize) -> Result<u32, Error> {
    array_at(buf, off).map(u32::from_le_bytes)
}

/// A little-endian `u64` at `off`.
///
/// # Errors
///
/// [`Error::Truncated`] when the range is outside `buf`.
pub fn u64_at(buf: &[u8], off: usize) -> Result<u64, Error> {
    array_at(buf, off).map(u64::from_le_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_little_endian_and_refuses_past_the_end() {
        let b = [1u8, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(u16_at(&b, 0), Ok(0x0201));
        assert_eq!(u32_at(&b, 4), Ok(0x0807_0605));
        assert_eq!(u64_at(&b, 0), Ok(0x0807_0605_0403_0201));
        assert_eq!(u64_at(&b, 1), Err(Error::Truncated));
        assert_eq!(u16_at(&b, usize::MAX), Err(Error::Truncated));
        assert_eq!(u8_at(&b, 8), Err(Error::Truncated));
    }
}
