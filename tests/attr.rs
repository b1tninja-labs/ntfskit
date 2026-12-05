//! Stubs for the `attr` rows of `ROADMAP.md`. Each is `#[ignore]`d until its row is built: fill in, never delete.

#[test]
#[ignore = "ntfs.attr.header: not built (M2)"]
fn walk_stops_at_the_end_marker() {}

#[test]
#[ignore = "ntfs.attr.header: not built (M2)"]
fn zero_or_overlong_length_is_corrupt() {}

#[test]
#[ignore = "ntfs.attr.header: not built (M2)"]
fn name_is_utf16_and_bounds_checked() {}

#[test]
#[ignore = "ntfs.attr.types: not built (M2)"]
fn known_codes_map_to_their_names() {}

#[test]
#[ignore = "ntfs.attr.types: not built (M2)"]
fn unknown_type_is_carried_not_refused() {}

#[test]
#[ignore = "ntfs.attr.resident: not built (M2)"]
fn resident_value_is_sliced_by_offset_and_length() {}

#[test]
#[ignore = "ntfs.attr.resident: not built (M2)"]
fn value_outside_attribute_is_refused() {}

#[test]
#[ignore = "ntfs.attr.nonresident: not built (M2)"]
fn sizes_are_read_at_their_offsets() {}

#[test]
#[ignore = "ntfs.attr.nonresident: not built (M2)"]
fn size_ordering_violation_is_refused() {}

#[test]
#[ignore = "ntfs.attr.nonresident: not built (M2)"]
fn vcn_range_must_match_allocation() {}

#[test]
#[ignore = "ntfs.attr.flags: not built (M2)"]
fn flags_are_decoded() {}

#[test]
#[ignore = "ntfs.attr.flags: not built (M2)"]
fn encrypted_content_is_refused() {}

#[test]
#[ignore = "ntfs.attr.flags: not built (M2)"]
fn compressed_resident_is_corrupt() {}

#[test]
#[ignore = "ntfs.attr.filename: not built (M2)"]
fn fields_are_read_at_their_offsets() {}

#[test]
#[ignore = "ntfs.attr.filename: not built (M2)"]
fn namespace_values() {}

#[test]
#[ignore = "ntfs.attr.filename: not built (M2)"]
fn name_length_past_value_is_refused() {}

#[test]
#[ignore = "ntfs.attr.filename: not built (M2)"]
fn unpaired_surrogate_is_kept() {}

#[test]
#[ignore = "ntfs.attr.stdinfo: not built (M2)"]
fn short_and_long_forms_are_read() {}
