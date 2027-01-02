//! fixup: update sequence array fix-ups (row `ntfs.record.fixup`).
//!
//! Layout (secondary, `docs/sources.md` "Update sequence array"; LIBFSNTFS 5.4, FLATCAP
//! `fixup.html`): at the offset the record header gives sits a 2-byte update sequence number
//! followed by one 2-byte original value per protected block. When the record was written the last
//! 2 bytes of every block were replaced by the number; a reader checks each tail equals the number
//! and puts the original values back. One real volume (512-byte sectors) agreed with the 512-byte
//! stride and the count (`docs/sources.md`, "Real-volume check"); 4Kn sectors are unverified.
//!
//! Rules this module enforces (the sources are silent or in conflict where marked **choice**):
//!
//! - `block_size` is a parameter. The sources say 512 and "sector" interchangeably, so the stride
//!   on a 4Kn volume is open; [`DEFAULT_BLOCK_SIZE`] is 512. **Choice:** it must be a power of two
//!   of at least [`MIN_BLOCK_SIZE`], and the record length must be a multiple of it.
//! - The count (number plus originals) must equal `record_len / block_size + 1` **exactly**. LF
//!   notes there can be more values than sectors; no source says what the extra values mean, so
//!   **choice:** a larger count is refused rather than guessed at, as is a smaller one.
//! - The array must lie wholly inside the record, must start at or after offset 8 (past the
//!   signature, the array offset and the count), and must not overlap any protected tail.
//! - Every tail is checked before anything is written; on any error the buffer is unchanged.

use crate::Error;
use crate::le::{u8_at, u16_at};

/// The protected block size used unless the caller knows better: 512 bytes.
pub const DEFAULT_BLOCK_SIZE: usize = 512;

/// Smallest block size accepted. **Choice:** keeps every tail clear of the 42-byte record header.
pub const MIN_BLOCK_SIZE: usize = 64;

/// Smallest array offset accepted: after the 4-byte signature, 2-byte offset and 2-byte count.
const MIN_USA_OFFSET: usize = 8;

/// Validate the update sequence array of the record in `buf` and restore the original values.
///
/// `buf` is the whole record (its length is the record size). `usa_offset` and `usa_count` are the
/// header fields. All tails are verified first; only then are the originals written, so an error
/// leaves `buf` untouched.
///
/// # Errors
///
/// - [`Error::Invalid`] for a bad block size, a count that is not `buf.len() / block_size + 1`,
///   or an array that starts too early or overlaps a protected tail.
/// - [`Error::Truncated`] when the array runs past the record.
/// - [`Error::Corrupt`] when a block's last 2 bytes differ from the update sequence number.
pub fn apply(
    buf: &mut [u8],
    usa_offset: usize,
    usa_count: usize,
    block_size: usize,
) -> Result<(), Error> {
    if block_size < MIN_BLOCK_SIZE || !block_size.is_power_of_two() {
        return Err(Error::Invalid("fix-up block size"));
    }
    let len = buf.len();
    if len == 0 || len % block_size != 0 {
        return Err(Error::Invalid(
            "record size is not a multiple of the block size",
        ));
    }
    let blocks = len / block_size;
    if usa_count != blocks + 1 {
        return Err(Error::Invalid("update sequence count"));
    }
    if usa_offset < MIN_USA_OFFSET {
        return Err(Error::Invalid("update sequence offset"));
    }
    let array_len = usa_count
        .checked_mul(2)
        .ok_or(Error::Limit("fix-up count"))?;
    let array_end = usa_offset.checked_add(array_len).ok_or(Error::Truncated)?;
    if array_end > len {
        return Err(Error::Truncated);
    }
    // The array may not overlap a tail: restoring would overwrite part of the array.
    for block in 1..=blocks {
        let tail = block * block_size - 2;
        if tail < array_end && tail + 2 > usa_offset {
            return Err(Error::Invalid(
                "update sequence array overlaps a block tail",
            ));
        }
    }
    let usn = u16_at(buf, usa_offset)?;
    // Pass 1: verify every tail.
    for block in 1..=blocks {
        let tail = block * block_size - 2;
        if u16_at(buf, tail)? != usn {
            return Err(Error::Corrupt("update sequence mismatch"));
        }
    }
    // Pass 2: restore. Every index below was bounds-checked above.
    for block in 1..=blocks {
        let tail = block * block_size - 2;
        let orig_at = usa_offset + 2 * block;
        let lo = u8_at(buf, orig_at)?;
        let hi = u8_at(buf, orig_at + 1)?;
        let dst = buf.get_mut(tail..tail + 2).ok_or(Error::Truncated)?;
        dst[0] = lo;
        dst[1] = hi;
    }
    Ok(())
}
