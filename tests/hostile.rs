//! Stubs for the `hostile` rows of `ROADMAP.md`. Each is `#[ignore]`d until its row is built: fill in, never delete.

#[test]
#[ignore = "ntfs.hostile.alloc: not built (M5)"]
fn crafted_counts_and_lengths_error_without_allocating() {}

#[test]
#[ignore = "ntfs.hostile.truncate: not built (M5)"]
fn truncation_and_bitflip_sweep_never_panics() {}

#[test]
#[ignore = "ntfs.noio: not built (M5)"]
fn core_has_no_io_and_no_unsafe() {}

#[test]
#[ignore = "ntfs.noio: not built (M5)"]
fn dirty_volume_is_reported_not_replayed() {}
