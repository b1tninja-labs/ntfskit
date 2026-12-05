//! Stubs for the `index` rows of `ROADMAP.md`. Each is `#[ignore]`d until its row is built: fill in, never delete.

#[test]
#[ignore = "ntfs.index.root: not built (M4)"]
fn root_header_is_read() {}

#[test]
#[ignore = "ntfs.index.root: not built (M4)"]
fn unknown_collation_is_unsupported() {}

#[test]
#[ignore = "ntfs.index.root: not built (M4)"]
fn node_offsets_are_bounds_checked() {}

#[test]
#[ignore = "ntfs.index.alloc: not built (M4)"]
fn indx_record_is_read_with_fixups() {}

#[test]
#[ignore = "ntfs.index.alloc: not built (M4)"]
fn vcn_mismatch_is_corrupt() {}

#[test]
#[ignore = "ntfs.index.alloc: not built (M4)"]
fn subnode_outside_allocation_is_refused() {}

#[test]
#[ignore = "ntfs.index.alloc: not built (M4)"]
fn tree_loop_and_depth_cap() {}

#[test]
#[ignore = "ntfs.index.entry: not built (M4)"]
fn entry_fields_are_read() {}

#[test]
#[ignore = "ntfs.index.entry: not built (M4)"]
fn last_entry_has_no_key() {}

#[test]
#[ignore = "ntfs.index.entry: not built (M4)"]
fn zero_or_overlong_entry_is_corrupt() {}

#[test]
#[ignore = "ntfs.index.entry: not built (M4)"]
fn flag_width_conflict_is_resolved() {}

#[test]
#[ignore = "ntfs.index.lookup: not built (M4)"]
fn finds_a_name_in_a_leaf() {}

#[test]
#[ignore = "ntfs.index.lookup: not built (M4)"]
fn finds_a_name_in_a_branch_entry() {}

#[test]
#[ignore = "ntfs.index.lookup: not built (M4)"]
fn case_insensitive_match_uses_upcase() {}

#[test]
#[ignore = "ntfs.index.lookup: not built (M4)"]
fn listing_yields_each_entry_once() {}

#[test]
#[ignore = "ntfs.path.resolve: not built (M4)"]
fn resolves_windows_system32_config_system() {}

#[test]
#[ignore = "ntfs.path.resolve: not built (M4)"]
fn missing_component_is_not_found() {}

#[test]
#[ignore = "ntfs.path.resolve: not built (M4)"]
fn reparse_point_is_refused() {}

#[test]
#[ignore = "ntfs.path.resolve: not built (M4)"]
fn depth_cap() {}
