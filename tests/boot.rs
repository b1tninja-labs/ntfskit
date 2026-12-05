//! Stubs for the `boot` rows of `ROADMAP.md`. Each is `#[ignore]`d until its row is built: fill in, never delete.

#[test]
#[ignore = "ntfs.boot.bpb: not built (M1)"]
fn signature_and_geometry_are_read() {}

#[test]
#[ignore = "ntfs.boot.bpb: not built (M1)"]
fn bad_signature_is_refused() {}

#[test]
#[ignore = "ntfs.boot.bpb: not built (M1)"]
fn cluster_size_bounds_are_enforced() {}

#[test]
#[ignore = "ntfs.boot.bpb: not built (M1)"]
fn mft_outside_volume_is_refused() {}

#[test]
#[ignore = "ntfs.boot.recordsize: not built (M1)"]
fn negative_size_byte_is_a_power_of_two() {}

#[test]
#[ignore = "ntfs.boot.recordsize: not built (M1)"]
fn positive_size_byte_is_clusters() {}

#[test]
#[ignore = "ntfs.boot.recordsize: not built (M1)"]
fn invalid_sizes_are_refused() {}

#[test]
#[ignore = "ntfs.boot.recordsize: not built (M1)"]
fn four_kib_record_is_accepted() {}
