//! Data runs (row `ntfs.attr.runs`; `docs/sources.md`, "Data runs": FLATCAP `data_runs.html`,
//! LIBFSNTFS 5.5.5).
//!
//! A non-resident attribute stores where its clusters are as a list of runs. Each run starts with a
//! header byte: the low nibble is the byte count of the length field, the high nibble the byte
//! count of the offset field. The length is unsigned; the offset is **signed** and relative to the
//! LCN of the previous run (the first run is relative to 0). An offset size of 0 marks a sparse run
//! with no clusters on disk. A header of `0x00` ends the list. FLATCAP's worked example is
//! `21 18 34 56 00`: 0x18 clusters at LCN 0x5634.
//!
//! Both sources are secondary; one real volume's streams read through this decoder
//! (`docs/sources.md`, "Real-volume check"). The sources are silent on
//! the points below, so this module decides them and the tests pin the decisions:
//!
//! * A slice that ends at a run boundary without a `0x00` header is **accepted**: the attribute
//!   value is bounded by its own length, so the terminator is a convenience, not a requirement. A
//!   slice that ends inside a run (header or fields cut off) is [`Error::Truncated`].
//! * Bytes after the `0x00` terminator are ignored (slack in the attribute).
//! * A field width over 8 is [`Error::Invalid`]. A length width of 0 (a non-zero header whose low
//!   nibble is 0) and a length of 0 are [`Error::Invalid`]: a run that holds no clusters has no
//!   meaning in the sources.
//! * A run whose LCN would be negative, or whose clusters would extend past the volume, is
//!   [`Error::Corrupt`]; the volume size comes from [`Limits::total_clusters`].
//! * A sparse run does not change the running LCN, so the offset of the next real run is relative
//!   to the last real run.
//! * Overlapping runs are not detected here: the sources say nothing about what they mean.

use crate::Error;
use alloc::vec::Vec;

/// One extent of an attribute: `length` clusters starting at virtual cluster `vcn`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// First virtual cluster number of the run.
    pub vcn: u64,
    /// Number of clusters, never 0 when produced by [`decode`].
    pub length: u64,
    /// First logical cluster number on the volume, or `None` for a sparse run.
    pub lcn: Option<u64>,
}

/// Bounds enforced while decoding, so untrusted lists cannot size an allocation or leave the volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most runs accepted; the run that would be number `max_runs + 1` is [`Error::Limit`].
    pub max_runs: usize,
    /// Clusters on the volume; every run with an LCN must lie below this.
    pub total_clusters: u64,
}

/// Decode a run list. `first_vcn` is the starting VCN of the attribute (or of this extent).
///
/// # Errors
///
/// [`Error::Truncated`] when the slice ends inside a run; [`Error::Invalid`] for a field width over
/// 8 or a zero length; [`Error::Limit`] past `limits.max_runs`; [`Error::Corrupt`] when the VCN
/// overflows or an LCN is negative, overflows or reaches past `limits.total_clusters`.
pub fn decode(data: &[u8], first_vcn: u64, limits: Limits) -> Result<Vec<Run>, Error> {
    let mut runs = Vec::new();
    let mut pos = 0usize;
    let mut vcn = first_vcn;
    let mut lcn: i64 = 0;
    while let Some(&header) = data.get(pos) {
        if header == 0 {
            break;
        }
        pos += 1;
        let len_size = usize::from(header & 0x0f);
        let off_size = usize::from(header >> 4);
        if len_size == 0 {
            return Err(Error::Invalid("data run length width"));
        }
        if len_size > 8 || off_size > 8 {
            return Err(Error::Invalid("data run field width"));
        }
        let len_end = pos.checked_add(len_size).ok_or(Error::Truncated)?;
        let off_end = len_end.checked_add(off_size).ok_or(Error::Truncated)?;
        let len_bytes = data.get(pos..len_end).ok_or(Error::Truncated)?;
        let off_bytes = data.get(len_end..off_end).ok_or(Error::Truncated)?;
        pos = off_end;

        if runs.len() >= limits.max_runs {
            return Err(Error::Limit("data runs"));
        }
        let length = unsigned_le(len_bytes);
        if length == 0 {
            return Err(Error::Invalid("data run length"));
        }
        let run_lcn = if off_size == 0 {
            None
        } else {
            let delta = signed_le(off_bytes);
            lcn = lcn
                .checked_add(delta)
                .ok_or(Error::Corrupt("data run LCN overflow"))?;
            let start = u64::try_from(lcn).map_err(|_| Error::Corrupt("negative data run LCN"))?;
            let end = start
                .checked_add(length)
                .ok_or(Error::Corrupt("data run LCN overflow"))?;
            if end > limits.total_clusters {
                return Err(Error::Corrupt("data run past the volume"));
            }
            Some(start)
        };
        runs.push(Run {
            vcn,
            length,
            lcn: run_lcn,
        });
        vcn = vcn
            .checked_add(length)
            .ok_or(Error::Corrupt("data run VCN overflow"))?;
    }
    Ok(runs)
}

/// Little-endian unsigned value of 1 to 8 bytes.
fn unsigned_le(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .rev()
        .fold(0u64, |acc, &b| (acc << 8) | u64::from(b))
}

/// Little-endian two's complement value of 1 to 8 bytes, sign-extended.
fn signed_le(bytes: &[u8]) -> i64 {
    let negative = bytes.last().is_some_and(|b| b & 0x80 != 0);
    let mut buf = if negative { [0xffu8; 8] } else { [0u8; 8] };
    for (dst, src) in buf.iter_mut().zip(bytes) {
        *dst = *src;
    }
    i64::from_le_bytes(buf)
}

/// Sum of the run lengths, or `None` on overflow.
#[must_use]
pub fn total_clusters(runs: &[Run]) -> Option<u64> {
    runs.iter()
        .try_fold(0u64, |acc, r| acc.checked_add(r.length))
}

/// Check that the run lengths sum to `expected_clusters` (the allocation).
///
/// # Errors
///
/// [`Error::Corrupt`] when the sum differs or overflows.
pub fn check_allocation(runs: &[Run], expected_clusters: u64) -> Result<(), Error> {
    if total_clusters(runs) == Some(expected_clusters) {
        Ok(())
    } else {
        Err(Error::Corrupt("data runs do not sum to the allocation"))
    }
}

/// Map a virtual cluster to its place on the volume. Returns `(lcn, remaining)`: the LCN of `vcn`
/// (`None` inside a sparse run) and the clusters left in the run from `vcn` on. `None` when no run
/// holds `vcn`. `runs` must be in VCN order, as [`decode`] returns them; no allocation is made.
#[must_use]
pub fn lookup(runs: &[Run], vcn: u64) -> Option<(Option<u64>, u64)> {
    let idx = runs.partition_point(|r| r.vcn <= vcn);
    let run = runs.get(idx.checked_sub(1)?)?;
    let into = vcn.checked_sub(run.vcn)?;
    let remaining = run.length.checked_sub(into).filter(|&n| n > 0)?;
    let lcn = match run.lcn {
        Some(base) => Some(base.checked_add(into)?),
        None => None,
    };
    Some((lcn, remaining))
}
