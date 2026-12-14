//! A volume with a path tree and `$UpCase` (derived, not real).
//!
//! Built from the layouts in `docs/sources.md`; the `$UpCase` table layout is an inference there.
//! Geometry as [`image`] but 300 clusters: the MFT is 32 records at cluster 100, and the `$UpCase`
//! data (record 10, 128 KiB) fills clusters 140 to 267.

use super::*;

/// A `$FILE_NAME` body with an explicit namespace byte and file attribute flags.
pub fn file_name_key_ns(parent: u64, name: &str, namespace: u8, flags: u32) -> Vec<u8> {
    let mut k = file_name_key(parent, name);
    put32(&mut k, 56, flags);
    k[65] = namespace;
    k
}

/// Records of [`path_image`].
pub mod p {
    pub const ROOT: u64 = 5;
    pub const UPCASE: u64 = 10;
    /// Directory `scr`: its entries are stored out of order.
    pub const SCR: u64 = 20;
    /// A record that is not in use, named `Gone` in `Misc`.
    pub const GONE: u64 = 12;
    /// Directory `Loop` that contains itself.
    pub const LOOP: u64 = 21;
    /// Directory `Both`: two names that fold equal, DOS first.
    pub const BOTH: u64 = 22;
    /// Directory `Misc` with the odd cases.
    pub const MISC: u64 = 23;
    pub const WINDOWS: u64 = 24;
    pub const SYSTEM32: u64 = 25;
    pub const CONFIG: u64 = 26;
    pub const SYSTEM: u64 = 27;
    pub const SECURITY: u64 = 28;
    pub const PROGRAM_FILES: u64 = 29;
    /// A plain file whose root entry has the reparse flag.
    pub const FLAGGED: u64 = 30;
    /// A file whose record has a `$REPARSE_POINT` attribute.
    pub const WITH_ATTR: u64 = 31;
    /// Directory (record 13, unused by [`super::path_image`]) written by [`super::posix_image`].
    pub const POSIX: u64 = 13;
}

/// The content of `\Windows\System32\config\SYSTEM` in [`path_image`].
pub const SYSTEM_DATA: &[u8] = b"regf-derived-hive";

/// The `$UpCase` bytes of [`path_image`]: identity except `a`..`z` to upper case, U+00E9 to
/// U+00C9 and U+03C3 to U+03A3.
pub fn upcase_table() -> Vec<u8> {
    let mut v = Vec::with_capacity(131_072);
    for u in 0u32..65_536 {
        let m = match u {
            0x61..=0x7A => u - 0x20,
            0xE9 => 0xC9,
            0x3C3 => 0x3A3,
            other => other,
        };
        v.extend_from_slice(&u16::try_from(m).unwrap().to_le_bytes());
    }
    v
}

fn pentry(dir: u64, name: &str, target: u64, seq: u16, ns: u8, flags: u32) -> Vec<u8> {
    let key = file_name_key_ns(dir, name, ns, flags);
    index_entry(fileref(target, seq), Some(&key), None)
}

fn pdir(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut all = entries.to_vec();
    all.push(index_entry(0, None, None));
    dir_record(&[resident(0x90, "$I30", &index_root_value(4096, 4, &all))])
}

/// The path volume. Root (record 5) holds `Caf` with an acute e, `Loop`, `Misc`, `Program Files`
/// plus its DOS name `PROGRA~1`, and `Windows`. `Misc` holds `Both`, `Linka` (reparse flag in the
/// entry), `Linkb` (reparse attribute), `scr` and `Stale` (reference with the wrong sequence).
/// `Windows\System32\config` holds `SECURITY` and `SYSTEM` (resident [`SYSTEM_DATA`]). Entries are
/// sorted by upper-cased name except in `scr` and `Both`.
#[allow(clippy::too_many_lines)]
pub fn path_image() -> Vec<u8> {
    let mut v = image();
    v.resize(300 * CLUSTER, 0);
    put64(&mut v, 40, 600);
    put64(&mut v, 48, 100);
    let r = p::ROOT;
    let m = p::MISC;
    let root = pdir(&[
        pentry(r, "Caf\u{e9}", p::SECURITY, 1, 1, 0),
        pentry(r, "Loop", p::LOOP, 1, 1, 0),
        pentry(r, "Misc", p::MISC, 1, 1, 0),
        pentry(r, "Program Files", p::PROGRAM_FILES, 1, 1, 0),
        pentry(r, "PROGRA~1", p::PROGRAM_FILES, 1, 2, 0),
        pentry(r, "Windows", p::WINDOWS, 1, 1, 0),
    ]);
    let misc = pdir(&[
        pentry(m, "Both", p::BOTH, 1, 1, 0),
        pentry(m, "Gone", p::GONE, 1, 1, 0),
        pentry(m, "Linka", p::FLAGGED, 1, 1, 0x400),
        pentry(m, "Linkb", p::WITH_ATTR, 1, 1, 0),
        pentry(m, "scr", p::SCR, 1, 1, 0),
        pentry(m, "Stale", p::SECURITY, 9, 1, 0),
    ]);
    let upcase_runs = [0x21, 0x80, 0x8C, 0x00, 0x00];
    let recs: Vec<(u64, Vec<u8>)> = vec![
        (
            0,
            record(
                &[nonresident(
                    0x80,
                    &[0x11, 0x20, 0x64, 0x00],
                    31,
                    32768,
                    32768,
                    32768,
                )],
                true,
            ),
        ),
        (p::ROOT, root),
        (p::GONE, record(&[resident(0x80, "", b"x")], false)),
        (p::MISC, misc),
        (
            p::UPCASE,
            record(
                &[nonresident(
                    0x80,
                    &upcase_runs,
                    127,
                    131_072,
                    131_072,
                    131_072,
                )],
                true,
            ),
        ),
        (
            p::SCR,
            pdir(&[
                pentry(p::SCR, "b", p::SECURITY, 1, 1, 0),
                pentry(p::SCR, "a", p::SYSTEM, 1, 1, 0),
            ]),
        ),
        (p::LOOP, pdir(&[pentry(p::LOOP, "Loop", p::LOOP, 1, 1, 0)])),
        (
            p::BOTH,
            pdir(&[
                pentry(p::BOTH, "FILE", p::SECURITY, 1, 2, 0),
                pentry(p::BOTH, "file", p::SYSTEM, 1, 1, 0),
            ]),
        ),
        (
            p::WINDOWS,
            pdir(&[pentry(p::WINDOWS, "System32", p::SYSTEM32, 1, 1, 0)]),
        ),
        (
            p::SYSTEM32,
            pdir(&[pentry(p::SYSTEM32, "config", p::CONFIG, 1, 1, 0)]),
        ),
        (
            p::CONFIG,
            pdir(&[
                pentry(p::CONFIG, "SECURITY", p::SECURITY, 1, 1, 0),
                pentry(p::CONFIG, "SYSTEM", p::SYSTEM, 1, 1, 0),
            ]),
        ),
        (p::SYSTEM, record(&[resident(0x80, "", SYSTEM_DATA)], true)),
        (p::SECURITY, record(&[resident(0x80, "", b"sec")], true)),
        (p::PROGRAM_FILES, record(&[resident(0x80, "", b"pf")], true)),
        (p::FLAGGED, record(&[resident(0x80, "", b"flag")], true)),
        (
            p::WITH_ATTR,
            record(
                &[resident(0x80, "", b"rp"), resident(0xC0, "", &[0u8; 8])],
                true,
            ),
        ),
    ];
    for (i, rec) in &recs {
        let at = 100 * CLUSTER + usize::try_from(*i).unwrap() * 1024;
        v[at..at + 1024].copy_from_slice(rec);
    }
    let table = upcase_table();
    v[140 * CLUSTER..140 * CLUSTER + table.len()].copy_from_slice(&table);
    v
}

/// The extension record [`reparse_list_image`] puts the `$REPARSE_POINT` in.
pub const REPARSE_EXT: u64 = 11;
/// The cluster [`reparse_list_image`] keeps a non-resident list in.
pub const REPARSE_LIST_LCN: usize = 280;

/// [`path_image`] with record [`p::WITH_ATTR`] (`Misc\Linkb`) replaced by a base record that has no
/// `$REPARSE_POINT` of its own, only `list` (a whole `$ATTRIBUTE_LIST` attribute) and `$DATA`; record
/// [`REPARSE_EXT`] is an extension record of it holding a `$REPARSE_POINT`. `clusters` is written
/// at [`REPARSE_LIST_LCN`] (the value of a non-resident list). Derived, not real.
pub fn reparse_list_image(list: Vec<u8>, clusters: &[u8]) -> Vec<u8> {
    let mut v = path_image();
    let base = record(&[list, resident(0x80, "", b"rp")], true);
    let ext = record_ext(
        &[resident(0xC0, "", &[0u8; 8])],
        true,
        1,
        fileref(p::WITH_ATTR, 1),
    );
    for (i, rec) in [(p::WITH_ATTR, base), (REPARSE_EXT, ext)] {
        let at = 100 * CLUSTER + usize::try_from(i).unwrap() * 1024;
        v[at..at + 1024].copy_from_slice(&rec);
    }
    let at = REPARSE_LIST_LCN * CLUSTER;
    v[at..at + clusters.len()].copy_from_slice(clusters);
    v
}

/// [`path_image`] plus a directory (record [`p::POSIX`]) holding two POSIX-namespace (0) names that
/// differ only in case, `Foo` first (to `SYSTEM`) then `foo` (to `SECURITY`), then `Bar` (to
/// `PROGRAM_FILES`). Derived, not real: the folded-equal pair is stored in the order given.
pub fn posix_image() -> Vec<u8> {
    let mut v = path_image();
    let d = p::POSIX;
    let dir = pdir(&[
        pentry(d, "Bar", p::PROGRAM_FILES, 1, 0, 0),
        pentry(d, "Foo", p::SYSTEM, 1, 0, 0),
        pentry(d, "foo", p::SECURITY, 1, 0, 0),
    ]);
    let at = 100 * CLUSTER + usize::try_from(d).unwrap() * 1024;
    v[at..at + 1024].copy_from_slice(&dir);
    v
}
