//! Stubs for the `read` rows of `ROADMAP.md`. Each is `#[ignore]`d until its row is built: fill in, never delete.

#[test]
#[ignore = "ntfs.read.stream: not built (M3)"]
fn resident_stream_reads() {}

#[test]
#[ignore = "ntfs.read.stream: not built (M3)"]
fn nonresident_stream_reads_through_runs() {}

#[test]
#[ignore = "ntfs.read.stream: not built (M3)"]
fn sparse_and_uninitialized_read_as_zero() {}

#[test]
#[ignore = "ntfs.read.stream: not built (M3)"]
fn read_past_end_is_an_error() {}

#[test]
#[ignore = "ntfs.read.stream: not built (M3)"]
fn huge_hole_is_one_extent() {}

#[test]
#[ignore = "ntfs.read.compressed: not built (M5)"]
fn uncompressed_unit_passes_through() {}

#[test]
#[ignore = "ntfs.read.compressed: not built (M5)"]
fn compressed_unit_decodes() {}

#[test]
#[ignore = "ntfs.read.compressed: not built (M5)"]
fn sparse_unit_is_zeros() {}

#[test]
#[ignore = "ntfs.read.compressed: not built (M5)"]
fn lznt1_output_overrun_is_refused() {}
