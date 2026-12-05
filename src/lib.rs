//! Read-only, sans-I/O NTFS volume reader: files and directories out of a volume, built for reading registry hives from Windows images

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
