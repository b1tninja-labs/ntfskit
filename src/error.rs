//! The one error type of the crate.

use core::fmt;

/// Why a read or a parse failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A read went past the end of the source, or the buffer ended before the structure did.
    Truncated,
    /// A field holds a value the layout in `docs/sources.md` does not permit.
    Invalid(&'static str),
    /// Well formed as far as it goes, but uses something this crate refuses (encryption, an
    /// unknown collation, a reparse point).
    Unsupported(&'static str),
    /// The volume contradicts itself (a fix-up mismatch, a loop, sizes out of order).
    Corrupt(&'static str),
    /// A count or length is valid for the format but exceeds a limit this crate enforces.
    Limit(&'static str),
    /// The caller's [`ByteSource`](crate::ByteSource) failed to deliver bytes it holds.
    Source,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("truncated volume"),
            Self::Invalid(what) => write!(f, "invalid {what}"),
            Self::Unsupported(what) => write!(f, "unsupported {what}"),
            Self::Corrupt(what) => write!(f, "corrupt {what}"),
            Self::Limit(what) => write!(f, "{what} over the limit"),
            Self::Source => f.write_str("byte source failed"),
        }
    }
}

impl core::error::Error for Error {}
