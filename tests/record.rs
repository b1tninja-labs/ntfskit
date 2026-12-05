//! Stubs for the `record` rows of `ROADMAP.md`. Each is `#[ignore]`d until its row is built: fill in, never delete.

#[test]
#[ignore = "ntfs.record.header: not built (M2)"]
fn fields_are_read_at_their_offsets() {}

#[test]
#[ignore = "ntfs.record.header: not built (M2)"]
fn baad_and_bad_magic_are_refused() {}

#[test]
#[ignore = "ntfs.record.header: not built (M2)"]
fn sizes_and_offsets_are_bounds_checked() {}

#[test]
#[ignore = "ntfs.record.header: not built (M2)"]
fn flag_names_conflict_is_resolved() {}

#[test]
#[ignore = "ntfs.record.fixup: not built (M2)"]
fn restores_originals_into_a_copy() {}

#[test]
#[ignore = "ntfs.record.fixup: not built (M2)"]
fn mismatched_tail_is_corrupt() {}

#[test]
#[ignore = "ntfs.record.fixup: not built (M2)"]
fn array_past_the_record_is_refused() {}

#[test]
#[ignore = "ntfs.record.fixup: not built (M2)"]
fn count_not_matching_record_size_is_refused() {}

#[test]
#[ignore = "ntfs.record.reference: not built (M2)"]
fn index_is_the_low_48_bits() {}

#[test]
#[ignore = "ntfs.record.reference: not built (M2)"]
fn stale_sequence_is_refused() {}

#[test]
#[ignore = "ntfs.record.reference: not built (M2)"]
fn high_64_of_the_128_bit_form_must_be_zero() {}
