//! lznt1: the LZNT1 decompressor (row `ntfs.read.compressed`, algorithm part).
//!
//! The algorithm is specified normatively by [MS-XCA] section 2.5 (LZNT1 Algorithm Details), with
//! a worked example in section 3.3. How NTFS arranges compression units around it is *not* in
//! [MS-XCA]; that part is secondary (`docs/sources.md`, FLATCAP compression.html) and is kept out
//! of this module except for the documented `unit_size` parameter of [`decompress_unit`].
//!
//! Buffer format ([MS-XCA] 2.5.1.1 and 2.5.1.2): a buffer is a series of chunks. A chunk starts
//! with a 16-bit little-endian header. A header of 0 is the `End_of_buffer` terminal. Otherwise bit
//! 15 says the chunk is compressed, bits 14..12 are a signature that MUST be 3, and bits 11..0
//! hold the chunk size minus three, where the size includes the two header bytes; so the body
//! after the header is `(bits 11..0) + 1` bytes long. The terminal is optional ("not required to
//! terminate the compressed buffer"), so the end of the input also ends the buffer.
//!
//! A compressed chunk body is flag groups ([MS-XCA] 2.5.1.3): a flag byte, then up to eight data
//! elements, bit 0 (low order) first; a set bit means a two-byte compressed word, a clear bit a
//! one-byte literal. Flag bits that correspond to bytes beyond the end of the chunk are ignored
//! ([MS-XCA] 2.5.3: the size in the header determines the last valid byte).
//!
//! A compressed word ([MS-XCA] 2.5.1.4) has a D-bit displacement in the high bits and an L-bit
//! length in the low bits, `D + L = 16`. With `U` the number of bytes already written *in the
//! current chunk*, `M` is the largest value in 4..=12 with `2^(M-1) < U`, or 4 if there is none,
//! and `D = M`. The actual displacement is the stored one plus 1 and the actual length the stored
//! one plus 3. The copy runs from the start of the source region forward, byte by byte, because
//! the source may overlap what is being written ([MS-XCA] 2.5.3).

use alloc::vec::Vec;

use crate::Error;
use crate::le::u16_at;

/// Uncompressed bytes per chunk: "Input streams are compressed in units of 4096 bytes"
/// ([MS-XCA] 2.5.3). A chunk that would decompress to more is refused.
pub const CHUNK_SIZE: usize = 4096;

/// Largest unit [`decompress_unit`] will build (a crate cap, not a format rule): a compression
/// unit is a power of two number of clusters, and no compressed NTFS cluster is above 4 KiB with
/// a unit of 16 clusters; 1 MiB leaves room for any real unit and refuses a size that came from a
/// hostile cluster-size or unit-shift field.
pub const MAX_UNIT_SIZE: usize = 1 << 20;

/// Decompress an LZNT1 buffer of whole chunks.
///
/// Decoding stops at an `End_of_buffer` header or at the end of `input`, whichever comes first;
/// bytes after an `End_of_buffer` header are ignored. The output never exceeds `max_output`
/// bytes, and the check happens before any byte is appended. The initial reservation is at most
/// `min(max_output, CHUNK_SIZE)`, so nothing in `input` sizes an allocation.
///
/// # Errors
///
/// - [`Error::Truncated`]: a chunk header is cut off, or a chunk's declared size runs past `input`.
/// - [`Error::Corrupt`]: a signature other than 3 ([MS-XCA] 2.5.1.2), a compressed word cut off
///   by the end of its chunk, a displacement reaching before the start of the chunk, or a chunk
///   that would decompress to more than [`CHUNK_SIZE`] bytes.
/// - [`Error::Limit`]: the output would exceed `max_output`.
pub fn decompress(input: &[u8], max_output: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(max_output.min(CHUNK_SIZE));
    run(input, max_output, &mut out)?;
    Ok(out)
}

/// Decompress one NTFS compression unit to exactly `unit_size` bytes.
///
/// Policy, which is NTFS's and not [MS-XCA]'s: when the chunks decode to fewer than `unit_size`
/// bytes the result is zero-padded up to `unit_size`; decoding to more is [`Error::Limit`].
/// `unit_size` comes from the caller (cluster size times the compression unit) and is capped at
/// [`MAX_UNIT_SIZE`] here too: this function allocates `unit_size` bytes on success, whatever the
/// input holds.
///
/// # Errors
///
/// As [`decompress`], with `unit_size` as the output limit; [`Error::Limit`] when `unit_size`
/// exceeds [`MAX_UNIT_SIZE`].
pub fn decompress_unit(input: &[u8], unit_size: usize) -> Result<Vec<u8>, Error> {
    if unit_size > MAX_UNIT_SIZE {
        return Err(Error::Limit("lznt1 unit size"));
    }
    let mut out = Vec::with_capacity(unit_size.min(CHUNK_SIZE));
    run(input, unit_size, &mut out)?;
    out.resize(unit_size, 0);
    Ok(out)
}

fn run(input: &[u8], limit: usize, out: &mut Vec<u8>) -> Result<(), Error> {
    let mut pos = 0usize;
    while pos < input.len() {
        let header = u16_at(input, pos)?;
        if header == 0 {
            // `End_of_buffer` ([MS-XCA] 2.5.1.2).
            break;
        }
        if (header >> 12) & 0x7 != 3 {
            return Err(Error::Corrupt("lznt1 chunk signature is not 3"));
        }
        let compressed = header & 0x8000 != 0;
        let body_len = usize::from(header & 0x0FFF) + 1;
        let start = pos + 2;
        let end = start + body_len;
        let body = input.get(start..end).ok_or(Error::Truncated)?;
        if compressed {
            decode_compressed(body, limit, out)?;
        } else {
            // Uncompressed chunk: the body is literal data ([MS-XCA] 2.5.1.2).
            reserve_room(out.len(), 0, body.len(), limit)?;
            out.extend_from_slice(body);
        }
        pos = end;
    }
    Ok(())
}

/// Refuse growth past the per-chunk cap or the caller's limit, before it happens.
fn reserve_room(total: usize, in_chunk: usize, add: usize, limit: usize) -> Result<(), Error> {
    if in_chunk.saturating_add(add) > CHUNK_SIZE {
        return Err(Error::Corrupt("lznt1 chunk decompresses past 4096 bytes"));
    }
    if total.saturating_add(add) > limit {
        return Err(Error::Limit("lznt1 output"));
    }
    Ok(())
}

/// The displacement field width for a word written when `written` bytes of the chunk exist
/// ([MS-XCA] 2.5.1.4): the largest M in 4..=12 with `2^(M-1) < written`, else 4.
fn displacement_bits(written: usize) -> u32 {
    let mut m = 4;
    while m < 12 && (1usize << m) < written {
        m += 1;
    }
    m
}

fn decode_compressed(body: &[u8], limit: usize, out: &mut Vec<u8>) -> Result<(), Error> {
    let base = out.len();
    let mut i = 0usize;
    while i < body.len() {
        let flags = body[i];
        i += 1;
        for bit in 0..8 {
            if i >= body.len() {
                // Unused flag bits past the end of the chunk are ignored ([MS-XCA] 2.5.3).
                break;
            }
            let written = out.len() - base;
            if flags >> bit & 1 == 0 {
                reserve_room(out.len(), written, 1, limit)?;
                out.push(body[i]);
                i += 1;
            } else {
                let pair = body
                    .get(i..i + 2)
                    .ok_or(Error::Corrupt("lznt1 compressed word cut off by chunk end"))?;
                i += 2;
                let word = usize::from(u16::from_le_bytes([pair[0], pair[1]]));
                let m = displacement_bits(written);
                let length_bits = 16 - m;
                let displacement = (word >> length_bits) + 1;
                let length = (word & ((1 << length_bits) - 1)) + 3;
                if displacement > written {
                    return Err(Error::Corrupt("lznt1 back-reference before chunk start"));
                }
                reserve_room(out.len(), written, length, limit)?;
                // Forward byte-by-byte: the source may overlap the destination.
                let from = out.len() - displacement;
                for k in 0..length {
                    let b = out[from + k];
                    out.push(b);
                }
            }
        }
    }
    Ok(())
}
