//! Read-only, sans-I/O NTFS volume reader: files and directories out of a volume, built for reading registry hives from Windows images
//!
//! `ntfskit` owns no file, socket, clock or random source. The caller supplies bytes through
//! [`ByteSource`]; every length, count and offset is checked against the volume and a cap before
//! it sizes an allocation or a loop, and the crate never writes a volume.
//!
//! **No normative specification of the NTFS on-disk format exists.** Every layout here is taken
//! from the secondary documents recorded in `docs/sources.md` (libfsntfs, Linux-NTFS). One real
//! Windows volume (512-byte sectors) agreed with them (`docs/sources.md`, "Real-volume check");
//! 4Kn sectors, the VCN unit of index records smaller than a cluster and a resident compressed
//! flag remain unverified. Module documentation cites the source and section.
#![no_std]

extern crate alloc;

pub mod attr;
pub mod attrlist;
pub mod boot;
pub mod dir;
pub mod filename;
pub mod fixup;
pub mod index;
pub mod le;
pub mod lznt1;
pub mod path;
pub mod record;
pub mod runs;
pub mod source;
pub mod volume;

mod error;

pub use error::Error;
pub use source::ByteSource;

/// The name of this crate, as Cargo knows it.
#[must_use]
pub const fn name() -> &'static str {
    env!("CARGO_PKG_NAME")
}

#[cfg(test)]
mod tests {
    #[test]
    fn name_is_the_package_name() {
        assert_eq!(super::name(), "ntfskit");
    }
}
