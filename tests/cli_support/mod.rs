//! A minimal NTFS-shaped volume builder and a runner for the built binary.
//!
//! **Derived, not real.** Copied in miniature from the root crate's `tests/common/mod.rs`, which
//! cannot be imported across crates; every byte is built by hand from the layouts in the root
//! crate's `docs/sources.md` (secondary documents). A test that passes on this image shows that
//! the code follows those layouts, not that Windows agrees with them.
//!
//! Geometry: 512-byte sectors, 1,024-byte clusters, 640 sectors (320 clusters), 1,024-byte file
//! records and index records of 4,096 bytes. The MFT is 128 records at cluster 8; its mirror (the
//! first four records) is at cluster 4. Records:
//!
//! - 0 `$MFT`, 1 and 2 empty in-use records, 3 `$Volume` (NTFS 3.1, flags from [`Opts`]);
//! - 5 the root, holding `big.bin`, `docs`, `hello.txt` and the DOS name `HELLO~1.TXT`;
//! - 6 `hello.txt`: resident [`HELLO`], a resident stream named `ads` holding [`ADS`], and
//!   `$STANDARD_INFORMATION` and `$FILE_NAME` attributes ([`TIMES`]);
//! - 7 `big.bin`: non-resident, two clusters at 300 ([`big`]);
//! - 8 `docs`, holding `note.txt` (9, resident [`NOTE`]);
//! - 10 `$UpCase` (128 KiB at clusters 140 to 267) only when [`Opts::upcase`] is set;
//! - with [`Opts::hostile`]: directories `h1` (16) and `h2` (17) full of names a host file system
//!   must not receive (`..`, separators, NUL, device names, an unpaired surrogate, names that
//!   collide once sanitized);
//! - with [`Opts::extras`]: directory `x` (34) holding two reparse points, `link1` (flag in the
//!   index key) and `link2` (a `$REPARSE_POINT` attribute), and the ordinary file `ok.txt`;
//!   directory `y` (35) holding `huge.bin` (a sparse file of 1 TiB), `torn.bin` (a run list
//!   that leaves the volume after the first cluster) and `bad.lz` (a compressed stream whose
//!   data is not LZNT1, so it opens and then fails on the first read) and `lp` (37, a directory
//!   that lists itself as `.` and as `again`);
//! - with [`Opts::deep`]: a chain of that many directories `d` below the root, then `leaf.txt`;
//! - with [`Opts::lists`], [`Opts::many_links`] and [`Opts::ads`]: files with `$ATTRIBUTE_LIST`s
//!   and named streams, see [`list_fixtures`], [`many_fixture`] and [`ads_fixtures`];
//! - with [`Opts::review`] and [`Opts::fan`]: hostile directories, see [`review_fixtures`] and
//!   [`fan_fixture`];
//! - with [`Opts::gaps`]: entries `extract` cannot copy and DOS-only names, see [`gap_fixtures`].
#![allow(dead_code)]

#[cfg(feature = "image")]
pub mod disk;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

pub const CLUSTER: usize = 1024;
const MFT_LCN: usize = 8;
const MFT_RECORDS: usize = 128;
const UPCASE_LCN: usize = 140;
const BIG_LCN: usize = 300;
const MIRROR_LCN: usize = 4;
const USN: u16 = 0x0007;
const INDX_ROOT_SIZE: u32 = 4096;
/// Marks bytes that go to cluster 280 instead of an MFT record.
const LIST_AT_280: u64 = u64::MAX;

/// The content of `\hello.txt`.
pub const HELLO: &[u8] = b"hello hive";
/// The content of `\hello.txt:ads`.
pub const ADS: &[u8] = b"alt";
/// The content of `\docs\note.txt`.
pub const NOTE: &[u8] = b"note";

/// The content of `\big.bin` (2,048 bytes).
pub fn big() -> Vec<u8> {
    (0..2048usize)
        .map(|i| u8::try_from((BIG_LCN * 31 + i) % 251).unwrap())
        .collect()
}

/// What to vary in the image.
#[derive(Clone, Copy, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Opts {
    /// Set the dirty flag in `$VOLUME_INFORMATION`.
    pub dirty: bool,
    /// Add `$UpCase` (record 10), so paths fold case with a real table.
    pub upcase: bool,
    /// Make the mirror's record 1 differ from the MFT's.
    pub mirror_differs: bool,
    /// Add directories `h1` and `h2` of hostile names.
    pub hostile: bool,
    /// Add directory `x` of oversized, torn and reparse entries.
    pub extras: bool,
    /// Add a chain of this many directories (named `d`) below the root, with a file at the end.
    pub deep: u32,
    /// Add directory `al` of files with attribute lists, good and bad.
    pub lists: bool,
    /// Add `many.txt`, with this many names, each in its own extension record (at most 65).
    pub many_links: u32,
    /// Add directory `s` of named streams, and a named stream `rs` on the root.
    pub ads: bool,
    /// Add directories `al8`, `dos`, `esc`, `rp` and `bad` (do not combine with `deep`,
    /// `many_links` or `lists`, which use the same records).
    pub review: bool,
    /// Add directory `fan`, whose tree has 12,800 reparse points below 1,831 directories.
    pub fan: bool,
    /// Add directories `stale` and `free` and the files `DOSONL~1.TXT` and `LONE~1.TXT`.
    pub gaps: bool,
    /// Add `sur` (120): a file whose streams have names that print alike.
    pub surrogates: bool,
}

/// The raw timestamps of `\hello.txt`'s `$STANDARD_INFORMATION`: created at the Unix epoch,
/// modified at the last ISO-representable instant, MFT-changed beyond it, accessed at zero.
pub const TIMES: [u64; 4] = [
    116_444_736_000_000_000,
    2_650_467_743_999_999_999,
    u64::MAX,
    0,
];

fn put16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

fn pad8(v: &mut Vec<u8>) {
    while v.len() % 8 != 0 {
        v.push(0);
    }
}

/// A resident attribute with an optional UTF-16 name.
fn resident(ty: u32, name: &str, value: &[u8]) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let name_off = 24usize;
    let value_off = (name_off + units.len() * 2).next_multiple_of(8);
    let mut a = vec![0u8; value_off];
    put32(&mut a, 0, ty);
    a[9] = u8::try_from(units.len()).unwrap();
    put16(&mut a, 10, if units.is_empty() { 0 } else { 24 });
    put16(&mut a, 14, 1);
    put32(&mut a, 16, u32::try_from(value.len()).unwrap());
    put16(&mut a, 20, u16::try_from(value_off).unwrap());
    for (i, u) in units.iter().enumerate() {
        put16(&mut a, name_off + i * 2, *u);
    }
    a.extend_from_slice(value);
    pad8(&mut a);
    let len = a.len();
    put32(&mut a, 4, u32::try_from(len).unwrap());
    a
}

/// A non-resident, unnamed attribute with the given run list bytes.
fn nonresident(ty: u32, runs: &[u8], last_vcn: u64, size: u64) -> Vec<u8> {
    let mut a = vec![0u8; 64];
    put32(&mut a, 0, ty);
    a[8] = 1;
    put16(&mut a, 14, 2);
    put64(&mut a, 24, last_vcn);
    put16(&mut a, 32, 64);
    put64(&mut a, 40, size);
    put64(&mut a, 48, size);
    put64(&mut a, 56, size);
    a.extend_from_slice(runs);
    pad8(&mut a);
    let len = a.len();
    put32(&mut a, 4, u32::try_from(len).unwrap());
    a
}

/// A 1,024-byte record holding `attrs`, with fix-ups applied as on disk.
fn record(attrs: &[Vec<u8>], flags: u16) -> Vec<u8> {
    let mut b = vec![0u8; 1024];
    b[..4].copy_from_slice(b"FILE");
    put16(&mut b, 4, 0x30);
    put16(&mut b, 6, 3);
    put16(&mut b, 16, 1);
    put16(&mut b, 18, 1);
    put16(&mut b, 20, 0x38);
    put16(&mut b, 22, flags);
    put32(&mut b, 28, 1024);
    let mut at = 0x38usize;
    for a in attrs {
        b[at..at + a.len()].copy_from_slice(a);
        at += a.len();
    }
    b[at..at + 4].copy_from_slice(&[0xFF; 4]);
    at += 8;
    put32(&mut b, 24, u32::try_from(at).unwrap());
    let t1 = [b[510], b[511]];
    let t2 = [b[1022], b[1023]];
    put16(&mut b, 0x30, USN);
    b[0x32..0x34].copy_from_slice(&t1);
    b[0x34..0x36].copy_from_slice(&t2);
    put16(&mut b, 510, USN);
    put16(&mut b, 1022, USN);
    b
}

fn file(attrs: &[Vec<u8>]) -> Vec<u8> {
    record(attrs, 1)
}

fn dir_record(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut all = entries.to_vec();
    all.push(index_entry(0, None));
    record(
        &[resident(0x90, "$I30", &index_root_value(&all))],
        0x0001 | 0x0002,
    )
}

/// A `$FILE_NAME` body with the given parent, name units, namespace byte and file flags.
fn file_name_key(parent: u64, units: &[u16], namespace: u8, flags: u32) -> Vec<u8> {
    let mut k = vec![0u8; 66 + units.len() * 2];
    put64(&mut k, 0, parent | (1 << 48));
    put64(&mut k, 40, 0x1122_3344_5566_7788);
    put64(&mut k, 48, 0x99);
    put32(&mut k, 56, flags);
    k[64] = u8::try_from(units.len()).unwrap();
    k[65] = namespace;
    for (i, u) in units.iter().enumerate() {
        put16(&mut k, 66 + i * 2, *u);
    }
    k
}

/// One index entry; `key` is `None` for the last entry.
fn index_entry(reference: u64, key: Option<&[u8]>) -> Vec<u8> {
    let key_len = key.map_or(0, <[u8]>::len);
    let len = (16 + key_len).next_multiple_of(8);
    let mut e = vec![0u8; len];
    put64(&mut e, 0, reference);
    put16(&mut e, 8, u16::try_from(len).unwrap());
    put16(&mut e, 10, u16::try_from(key_len).unwrap());
    put32(&mut e, 12, if key.is_none() { 2 } else { 0 });
    if let Some(k) = key {
        e[16..16 + k.len()].copy_from_slice(k);
    }
    e
}

/// An `$INDEX_ROOT` value for a file-name index (type 0x30, collation 1), leaf only.
fn index_root_value(entries: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = entries.concat();
    let total = u32::try_from(16 + body.len()).unwrap();
    let mut v = vec![0u8; 32];
    put32(&mut v, 0, 0x30);
    put32(&mut v, 4, 1);
    put32(&mut v, 8, INDX_ROOT_SIZE);
    v[12] = 4;
    put32(&mut v, 16, 16);
    put32(&mut v, 20, total);
    put32(&mut v, 24, total);
    v.extend(body);
    v
}

fn entry_units(dir: u64, units: &[u16], target: u64, namespace: u8, flags: u32) -> Vec<u8> {
    let key = file_name_key(dir, units, namespace, flags);
    index_entry(target | (1 << 48), Some(&key))
}

fn entry(dir: u64, name: &str, target: u64, namespace: u8) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    entry_units(dir, &units, target, namespace, 0)
}

/// The `$UpCase` bytes: identity except `a`..`z` to upper case.
fn upcase_table() -> Vec<u8> {
    let mut v = Vec::with_capacity(131_072);
    for u in 0u16..=u16::MAX {
        let m = if (0x61..=0x7A).contains(&u) {
            u - 0x20
        } else {
            u
        };
        v.extend_from_slice(&m.to_le_bytes());
    }
    v
}

fn u16s(name: &str) -> Vec<u16> {
    name.encode_utf16().collect()
}

/// The bytes of one volume.
#[allow(clippy::too_many_lines)]
pub fn build(opts: Opts) -> Vec<u8> {
    let mut v = vec![0u8; 320 * CLUSTER];
    v[0..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
    v[3..11].copy_from_slice(b"NTFS    ");
    put16(&mut v, 11, 512);
    v[13] = 2;
    put64(&mut v, 40, 640);
    put64(&mut v, 48, MFT_LCN as u64);
    put64(&mut v, 56, MIRROR_LCN as u64);
    v[64] = 0xF6; // 1,024-byte records
    v[68] = 4; // 4 clusters: 4,096-byte index records
    put64(&mut v, 72, 0xABCD_EF01_2345_6789);
    v[510] = 0x55;
    v[511] = 0xAA;

    let mut volume_info = vec![0u8; 12];
    volume_info[8] = 3;
    volume_info[9] = 1;
    put16(&mut volume_info, 10, u16::from(opts.dirty));

    let mut std_info = vec![0u8; 48];
    for (i, t) in TIMES.iter().enumerate() {
        put64(&mut std_info, i * 8, *t);
    }

    let root = 5u64;
    let docs = 8u64;
    let mut root_entries = vec![
        entry(root, "big.bin", 7, 1),
        entry(root, "docs", docs, 1),
        entry(root, "hello.txt", 6, 1),
        entry(root, "HELLO~1.TXT", 6, 2),
    ];
    let mut recs: Vec<(u64, Vec<u8>)> = vec![
        (
            0,
            file(&[nonresident(
                0x80,
                &[0x11, 0x80, 0x08, 0x00],
                MFT_RECORDS as u64 - 1,
                MFT_RECORDS as u64 * 1024,
            )]),
        ),
        (1, file(&[resident(0x80, "", b"")])),
        (2, file(&[resident(0x80, "", b"")])),
        (3, file(&[resident(0x70, "", &volume_info)])),
        (
            6,
            file(&[
                resident(0x10, "", &std_info),
                resident(0x30, "", &file_name_key(root, &u16s("hello.txt"), 1, 0)),
                resident(0x80, "", HELLO),
                resident(0x80, "ads", ADS),
            ]),
        ),
        (
            7,
            file(&[nonresident(0x80, &[0x21, 0x02, 0x2C, 0x01, 0x00], 1, 2048)]),
        ),
        (docs, dir_record(&[entry(docs, "note.txt", 9, 1)])),
        (9, file(&[resident(0x80, "", NOTE)])),
    ];
    if opts.upcase {
        recs.push((
            10,
            file(&[nonresident(
                0x80,
                &[0x21, 0x80, 0x8C, 0x00, 0x00],
                127,
                131_072,
            )]),
        ));
        let table = upcase_table();
        v[UPCASE_LCN * CLUSTER..UPCASE_LCN * CLUSTER + table.len()].copy_from_slice(&table);
    }
    if opts.hostile {
        let (h1, h2) = (16u64, 17u64);
        root_entries.push(entry(root, "h1", h1, 1));
        root_entries.push(entry(root, "h2", h2, 1));
        let first: Vec<(Vec<u16>, u64)> = vec![
            (u16s("a/b"), 18),
            (u16s("a\u{0}b"), 19),
            (u16s("a:b"), 20),
            (u16s("a_b"), 21),
            (vec![0x61, 0xD800, 0x62], 22),
        ];
        let second: Vec<(Vec<u16>, u64)> = vec![
            (u16s(".."), 23),
            (u16s("evil\\..\\..\\escape.txt"), 24),
            (u16s("nul"), 25),
            (u16s("con.txt"), 26),
            (u16s("trail. "), 27),
            (u16s("C:drive"), 28),
        ];
        for (dir, names) in [(h1, &first), (h2, &second)] {
            let entries: Vec<Vec<u8>> = names
                .iter()
                .map(|(n, t)| entry_units(dir, n, *t, 1, 0))
                .collect();
            recs.push((dir, dir_record(&entries)));
            for (_, t) in names {
                let body = format!("hostile {t}");
                recs.push((*t, file(&[resident(0x80, "", body.as_bytes())])));
            }
        }
    }
    if opts.extras {
        let x = 34u64;
        root_entries.push(entry(root, "x", x, 1));
        let key =
            |name: &str, target: u64, flags: u32| entry_units(x, &u16s(name), target, 1, flags);
        recs.push((
            x,
            dir_record(&[
                key("link1", 33, 0x400),
                key("link2", 30, 0),
                key("ok.txt", 33, 0),
            ]),
        ));
        let y = 35u64;
        root_entries.push(entry(root, "y", y, 1));
        recs.push((
            y,
            dir_record(&[
                entry_units(y, &u16s("huge.bin"), 31, 1, 0),
                entry_units(y, &u16s("torn.bin"), 32, 1, 0),
                entry_units(y, &u16s("bad.lz"), 36, 1, 0),
                entry_units(y, &u16s("lp"), 37, 1, 0),
            ]),
        ));
        recs.push((
            30,
            file(&[resident(0x80, "", b"rp"), resident(0xC0, "", &[0u8; 8])]),
        ));
        // 1 TiB of sparse run: 0x4000_0000 clusters of 1,024 bytes, no cluster number.
        recs.push((
            31,
            file(&[nonresident(
                0x80,
                &[0x04, 0x00, 0x00, 0x00, 0x40, 0x00],
                0x3FFF_FFFF,
                1 << 40,
            )]),
        ));
        // Two clusters declared: the first at BIG_LCN, the second far outside the volume.
        recs.push((
            32,
            file(&[nonresident(
                0x80,
                &[0x21, 0x01, 0x2C, 0x01, 0x21, 0x01, 0x00, 0x70, 0x00],
                1,
                2048,
            )]),
        ));
        recs.push((33, file(&[resident(0x80, "", b"secret")])));
        // A compressed stream of one 16-cluster unit: two real clusters at 310 holding bytes that
        // are not LZNT1 (0xFFFF is no chunk header), then 14 sparse clusters. It opens fine and
        // fails on the first read, after `extract` has made its temporary file.
        let mut bad = nonresident(0x80, &[0x21, 0x02, 0x36, 0x01, 0x01, 0x0E, 0x00], 15, 16384);
        bad[12] = 1;
        put16(&mut bad, 34, 4);
        recs.push((36, file(&[bad])));
        v[310 * CLUSTER..312 * CLUSTER].fill(0xFF);
        // A directory that lists itself twice, as `.` and as `again`.
        recs.push((
            37,
            dir_record(&[
                entry_units(37, &u16s("."), 37, 1, 0),
                entry_units(37, &u16s("again"), 37, 1, 0),
            ]),
        ));
    }
    if opts.deep > 0 {
        root_entries.push(entry(root, "d", 40, 1));
        for i in 0..u64::from(opts.deep) {
            let dir = 40 + i;
            let next = dir + 1;
            let child = if i + 1 == u64::from(opts.deep) {
                entry(dir, "leaf.txt", next, 1)
            } else {
                entry(dir, "d", next, 1)
            };
            recs.push((dir, dir_record(&[child])));
        }
        recs.push((
            40 + u64::from(opts.deep),
            file(&[resident(0x80, "", b"leaf")]),
        ));
    }
    if opts.lists {
        root_entries.push(entry(root, "al", 50, 1));
        list_fixtures(&mut v, &mut recs);
    }
    if opts.many_links > 0 {
        root_entries.push(entry(root, "many.txt", 59, 1));
        many_fixture(opts.many_links, &mut recs);
    }
    if opts.review {
        review_fixtures(&mut v, &mut root_entries, &mut recs);
    }
    if opts.fan {
        root_entries.push(entry(root, "fan", 90, 1));
        fan_fixture(&mut recs);
    }
    if opts.gaps {
        gap_fixtures(&mut root_entries, &mut recs);
    }
    if opts.surrogates {
        root_entries.push(entry(root, "sur", 120, 1));
        surrogate_fixture(&mut recs);
    }
    if opts.ads {
        root_entries.push(entry(root, "s", 11, 1));
        ads_fixtures(&mut recs);
        let mut all = root_entries.clone();
        all.push(index_entry(0, None));
        recs.push((
            root,
            record(
                &[
                    resident(0x80, "rs", b"root stream"),
                    resident(0x90, "$I30", &index_root_value(&all)),
                ],
                0x0001 | 0x0002,
            ),
        ));
    } else {
        recs.push((root, dir_record(&root_entries)));
    }
    for (i, rec) in &recs {
        if *i == LIST_AT_280 {
            v[280 * CLUSTER..280 * CLUSTER + rec.len()].copy_from_slice(rec);
            continue;
        }
        let at = MFT_LCN * CLUSTER + usize::try_from(*i).unwrap() * 1024;
        v[at..at + 1024].copy_from_slice(rec);
    }
    // The mirror: the first four records, byte for byte.
    let (from, to) = (MFT_LCN * CLUSTER, MIRROR_LCN * CLUSTER);
    v.copy_within(from..from + 4096, to);
    if opts.mirror_differs {
        // A different record 1: same shape, different content.
        let other = file(&[resident(0x80, "", b"differs")]);
        v[to + 1024..to + 2048].copy_from_slice(&other);
    }
    let data = big();
    v[BIG_LCN * CLUSTER..BIG_LCN * CLUSTER + data.len()].copy_from_slice(&data);
    v
}

/// `attr` with attribute id `id` (offset 14), so entries of a list can tell attributes apart.
fn with_id(mut attr: Vec<u8>, id: u16) -> Vec<u8> {
    put16(&mut attr, 14, id);
    attr
}

/// A non-resident extent of the `$DATA` stream `name`, starting at `first_vcn`; `size` is 0 for
/// a later extent.
fn extent(name: &str, id: u16, first_vcn: u64, runs: &[u8], last_vcn: u64, size: u64) -> Vec<u8> {
    let units = u16s(name);
    let runs_off = (64 + units.len() * 2).next_multiple_of(8);
    let mut a = vec![0u8; runs_off];
    put32(&mut a, 0, 0x80);
    a[8] = 1;
    a[9] = u8::try_from(units.len()).unwrap();
    put16(&mut a, 10, 64);
    put16(&mut a, 14, id);
    put64(&mut a, 16, first_vcn);
    put64(&mut a, 24, last_vcn);
    put16(&mut a, 32, u16::try_from(runs_off).unwrap());
    put64(&mut a, 40, size);
    put64(&mut a, 48, size);
    put64(&mut a, 56, size);
    for (i, u) in units.iter().enumerate() {
        put16(&mut a, 64 + i * 2, *u);
    }
    a.extend_from_slice(runs);
    pad8(&mut a);
    let len = a.len();
    put32(&mut a, 4, u32::try_from(len).unwrap());
    a
}

/// One `$ATTRIBUTE_LIST` entry.
fn listed(ty: u32, name: &str, vcn: u64, at: u64, sequence: u64, id: u16) -> Vec<u8> {
    let units = u16s(name);
    let len = (26 + units.len() * 2).next_multiple_of(8);
    let mut e = vec![0u8; len];
    put32(&mut e, 0, ty);
    put16(&mut e, 4, u16::try_from(len).unwrap());
    e[6] = u8::try_from(units.len()).unwrap();
    e[7] = 26;
    put64(&mut e, 8, vcn);
    put64(&mut e, 16, at | (sequence << 48));
    put16(&mut e, 24, id);
    for (i, u) in units.iter().enumerate() {
        put16(&mut e, 26 + i * 2, *u);
    }
    e
}

fn list_attribute(entries: &[Vec<u8>]) -> Vec<u8> {
    with_id(resident(0x20, "", &entries.concat()), 9)
}

/// An extension record of the base record `base`.
fn extension(attrs: &[Vec<u8>], base: u64, sequence: u64) -> Vec<u8> {
    let mut r = file(attrs);
    put64(&mut r, 32, base | (sequence << 48));
    r
}

fn link(parent: u64, name: &str, namespace: u8, id: u16) -> Vec<u8> {
    with_id(
        resident(0x30, "", &file_name_key(parent, &u16s(name), namespace, 0)),
        id,
    )
}

/// Directory `al` (50):
///
/// - `linked.txt` (51): only the unnamed data in the base record; `$STANDARD_INFORMATION` (the
///   [`TIMES`]), the names `linked.txt`, `other.txt` (parent `docs`) and `OTHER~1.TXT` (DOS), the
///   stream `far` and the first extent of `split` in record 52, the second extent in record 53
///   (`split` is clusters 314 and 316, 2,048 bytes);
/// - `notinuse.txt`, `wrongbase.txt`, `oldbase.txt` (the extension's base sequence is stale),
///   `staleentry.txt` (the list entry's sequence is stale), `missing.txt` (the entry names an
///   attribute that is not there), `nohead.txt` (a stream with no extent at VCN 0) and
///   `biglist.txt` (a non-resident list over 1 MiB).
fn list_fixtures(v: &mut [u8], recs: &mut Vec<(u64, Vec<u8>)>) {
    let dir = 50u64;
    let names = [
        ("linked.txt", 51u64),
        ("notinuse.txt", 54),
        ("wrongbase.txt", 56),
        ("oldbase.txt", 58),
        ("staleentry.txt", 39),
        ("missing.txt", 125),
        ("nohead.txt", 4),
        ("biglist.txt", 15),
    ];
    let entries: Vec<Vec<u8>> = names.iter().map(|(n, t)| entry(dir, n, *t, 1)).collect();
    recs.push((dir, dir_record(&entries)));
    let data = |id| with_id(resident(0x80, "", b"base data"), id);
    let mut std_info = vec![0u8; 48];
    for (i, t) in TIMES.iter().enumerate() {
        put64(&mut std_info, i * 8, *t);
    }
    recs.push((
        51,
        file(&[
            list_attribute(&[
                listed(0x10, "", 0, 52, 1, 1),
                listed(0x30, "", 0, 52, 1, 2),
                listed(0x30, "", 0, 52, 1, 3),
                listed(0x30, "", 0, 52, 1, 4),
                listed(0x80, "", 0, 51, 1, 1),
                listed(0x80, "far", 0, 52, 1, 5),
                listed(0x80, "split", 0, 52, 1, 6),
                listed(0x80, "split", 1, 53, 1, 1),
            ]),
            data(1),
        ]),
    ));
    recs.push((
        52,
        extension(
            &[
                with_id(resident(0x10, "", &std_info), 1),
                link(dir, "linked.txt", 1, 2),
                link(8, "other.txt", 1, 3),
                link(8, "OTHER~1.TXT", 2, 4),
                with_id(resident(0x80, "far", b"far away"), 5),
                extent("split", 6, 0, &[0x21, 0x01, 0x3A, 0x01, 0x00], 0, 2048),
            ],
            51,
            1,
        ),
    ));
    recs.push((
        53,
        extension(
            &[extent("split", 1, 1, &[0x21, 0x01, 0x3C, 0x01, 0x00], 1, 0)],
            51,
            1,
        ),
    ));
    v[314 * CLUSTER..315 * CLUSTER].fill(b'A');
    v[316 * CLUSTER..317 * CLUSTER].fill(b'B');
    // Each bad one: a base record whose list names one `$FILE_NAME` in `ext`.
    let mut bad = |base: u64, ext: u64, entry_sequence: u64, back: u64, back_sequence: u64| {
        recs.push((
            base,
            file(&[
                list_attribute(&[
                    listed(0x30, "", 0, ext, entry_sequence, 2),
                    listed(0x80, "", 0, base, 1, 1),
                ]),
                data(1),
            ]),
        ));
        let mut record = extension(&[link(dir, "name", 1, 2)], back, back_sequence);
        if base == 54 {
            put16(&mut record, 22, 0);
        }
        recs.push((ext, record));
    };
    bad(54, 55, 1, 54, 1);
    bad(56, 57, 1, 51, 1);
    bad(58, 38, 1, 58, 2);
    bad(39, 29, 2, 39, 1);
    recs.push((
        125,
        file(&[list_attribute(&[listed(0x80, "", 0, 125, 1, 7)]), data(1)]),
    ));
    recs.push((
        4,
        file(&[
            list_attribute(&[
                listed(0x80, "", 0, 4, 1, 1),
                listed(0x80, "tail", 1, 4, 1, 2),
            ]),
            data(1),
        ]),
    ));
    // 1,025 sparse clusters: a list value of 1,049,600 bytes.
    let mut big_list = nonresident(0x20, &[0x02, 0x01, 0x04, 0x00], 1024, 1025 * 1024);
    put16(&mut big_list, 14, 9);
    recs.push((15, file(&[big_list, data(1)])));
}

/// `many.txt` (59): `count` names `link<i>`, each alone in extension record `60 + i`.
fn many_fixture(count: u32, recs: &mut Vec<(u64, Vec<u8>)>) {
    assert!(count <= 65);
    let mut entries = vec![listed(0x80, "", 0, 59, 1, 1)];
    for i in 0..u64::from(count) {
        entries.push(listed(0x30, "", 0, 60 + i, 1, 2));
        recs.push((
            60 + i,
            extension(&[link(5, &format!("link{i}"), 1, 2)], 59, 1),
        ));
    }
    // 65 entries of 32 bytes do not fit a resident list, so it is non-resident at cluster 280.
    let value = entries.concat();
    let size = value.len() as u64;
    let clusters = value.len().div_ceil(CLUSTER);
    let runs = [0x21, u8::try_from(clusters).unwrap(), 0x18, 0x01, 0x00];
    let mut list = nonresident(0x20, &runs, clusters as u64 - 1, size);
    put64(&mut list, 40, (clusters * CLUSTER) as u64);
    put16(&mut list, 14, 9);
    recs.push((59, file(&[list, resident(0x80, "", b"many")])));
    recs.push((LIST_AT_280, value));
}

/// Directory `s` (11): `f` (12) with hostile named streams, a real file `f~C_x` (13), and the
/// directory `d` (14), which has a stream of its own.
fn ads_fixtures(recs: &mut Vec<(u64, Vec<u8>)>) {
    let dir = 11u64;
    recs.push((
        dir,
        dir_record(&[
            entry(dir, "d", 14, 1),
            entry(dir, "f", 12, 1),
            entry(dir, "f~C_x", 13, 1),
        ]),
    ));
    let mut attrs = vec![resident(0x80, "", b"main")];
    for name in [
        "..",
        "a/b\\..\\..\\escape",
        "C:x",
        "nul",
        "trail. ",
        "z\u{0}z",
        "q?",
        "q*",
    ] {
        attrs.push(resident(0x80, name, name.as_bytes()));
    }
    attrs.push(resident(0x80, "big", &[b'x'; 100]));
    // An unpaired surrogate: the second unit of the name `uu` becomes D800.
    let mut lone = resident(0x80, "uu", b"lone");
    put16(&mut lone, 26, 0xD800);
    attrs.push(lone);
    recs.push((12, file(&attrs)));
    recs.push((13, file(&[resident(0x80, "", b"real")])));
    let end = index_entry(0, None);
    recs.push((
        14,
        record(
            &[
                resident(0x80, "dirads", b"on a directory"),
                resident(0x90, "$I30", &index_root_value(&[end])),
            ],
            0x0001 | 0x0002,
        ),
    ));
}

/// `sur` (120): three streams that all print as `u` U+FFFD: `u` D800, `u` DC00 and the valid name
/// `u` U+FFFD itself.
fn surrogate_fixture(recs: &mut Vec<(u64, Vec<u8>)>) {
    let lone = |unit: u16, body: &[u8]| {
        let mut a = resident(0x80, "uu", body);
        put16(&mut a, 26, unit);
        a
    };
    recs.push((
        120,
        file(&[
            resident(0x80, "", b"main"),
            lone(0xD800, b"high"),
            lone(0xDC00, b"low!"),
            resident(0x80, "u\u{fffd}", b"real"),
        ]),
    ));
}

/// The name of the file in `esc`: an escape sequence, a right-to-left override and a C1 CSI.
pub const ESC_NAME: &str = "a\u{1b}[2J\u{202e}b\u{9b}.txt";

/// A compressed stream of 65 units of 16 KiB: 64 sparse ones (the first 1 MiB reads as zeros),
/// then one whose data at cluster 310 is not LZNT1, so a copy fails after its first chunk.
fn fails_after_a_chunk() -> Vec<u8> {
    let runs = [0x02, 0x00, 0x04, 0x21, 0x02, 0x36, 0x01, 0x01, 0x0E, 0x00];
    let mut a = nonresident(0x80, &runs, 65 * 16 - 1, 65 * 16384);
    a[12] = 1;
    put16(&mut a, 34, 4);
    a
}

/// - `al8` (100): `longfilename.txt`, `LONGFI~1.TXT`, `longdirectoryname` (with `one.txt`) and
///   `LONGDI~1` (with `two.txt`), all Win32 names of different records;
/// - `dos` (107): `ONLY~1.TXT`, a DOS name without a twin, and `long name.txt` with its twin;
/// - `esc` (111): [`ESC_NAME`], which has a stream with an escape in its name, and a reparse
///   point `r<ESC><RLO>`;
/// - `rp` (113): `listed`, whose `$REPARSE_POINT` is only in its `$ATTRIBUTE_LIST`, and `ok.txt`;
/// - `bad` (117): `a.lz` and `b.lz` (one record, [`fails_after_a_chunk`]), `baddir` (a corrupt
///   index), `enc.bin` (encrypted), `torn.bin` (a run past the volume), `unreadable.bin` (no
///   `FILE` signature) and, last, `z.txt`, which is fine.
#[allow(clippy::too_many_lines)] // one record after another
fn review_fixtures(v: &mut [u8], root_entries: &mut Vec<Vec<u8>>, recs: &mut Vec<(u64, Vec<u8>)>) {
    let text = |body: &str| file(&[resident(0x80, "", body.as_bytes())]);
    for (name, at) in [
        ("al8", 100u64),
        ("dos", 107),
        ("esc", 111),
        ("rp", 113),
        ("bad", 117),
    ] {
        root_entries.push(entry(5, name, at, 1));
    }
    recs.push((
        100,
        dir_record(&[
            entry(100, "longfilename.txt", 101, 1),
            entry(100, "LONGFI~1.TXT", 102, 1),
            entry(100, "longdirectoryname", 103, 1),
            entry(100, "LONGDI~1", 104, 1),
        ]),
    ));
    recs.push((101, text("first")));
    recs.push((102, text("second")));
    recs.push((103, dir_record(&[entry(103, "one.txt", 105, 1)])));
    recs.push((104, dir_record(&[entry(104, "two.txt", 106, 1)])));
    recs.push((105, text("one")));
    recs.push((106, text("two")));
    recs.push((
        107,
        dir_record(&[
            entry(107, "long name.txt", 109, 1),
            entry(107, "LONGNA~1.TXT", 109, 2),
            entry(107, "ONLY~1.TXT", 108, 2),
        ]),
    ));
    recs.push((108, text("only")));
    recs.push((109, text("long")));
    recs.push((
        111,
        dir_record(&[
            entry(111, ESC_NAME, 112, 1),
            entry_units(111, &u16s("r\u{1b}\u{202e}"), 112, 1, 0x400),
        ]),
    ));
    recs.push((
        112,
        file(&[
            resident(0x30, "", &file_name_key(111, &u16s(ESC_NAME), 1, 0)),
            resident(0x80, "", b"esc"),
            resident(0x80, "s\u{1b}\u{202e}t", b"stream"),
        ]),
    ));
    recs.push((
        113,
        dir_record(&[entry(113, "listed", 114, 1), entry(113, "ok.txt", 116, 1)]),
    ));
    recs.push((
        114,
        file(&[
            list_attribute(&[
                listed(0x80, "", 0, 114, 1, 1),
                listed(0xC0, "", 0, 115, 1, 2),
            ]),
            with_id(resident(0x80, "", b"behind a reparse point"), 1),
        ]),
    ));
    recs.push((
        115,
        extension(&[with_id(resident(0xC0, "", &[0u8; 8]), 2)], 114, 1),
    ));
    recs.push((116, text("fine")));
    recs.push((
        117,
        dir_record(&[
            entry(117, "a.lz", 118, 1),
            entry(117, "b.lz", 118, 1),
            entry(117, "baddir", 119, 1),
            entry(117, "enc.bin", 120, 1),
            entry(117, "torn.bin", 121, 1),
            entry(117, "unreadable.bin", 122, 1),
            entry(117, "z.txt", 116, 1),
        ]),
    ));
    recs.push((118, file(&[fails_after_a_chunk()])));
    v[310 * CLUSTER..312 * CLUSTER].fill(0xFF);
    recs.push((
        119,
        record(&[resident(0x90, "$I30", &[0u8; 4])], 0x0001 | 0x0002),
    ));
    let mut encrypted = resident(0x80, "", b"ciphertext");
    put16(&mut encrypted, 12, 0x4000);
    recs.push((120, file(&[encrypted])));
    recs.push((
        121,
        file(&[nonresident(
            0x80,
            &[0x21, 0x01, 0x2C, 0x01, 0x21, 0x01, 0x00, 0x70, 0x00],
            1,
            2048,
        )]),
    ));
    let mut unreadable = text("x");
    unreadable[..4].copy_from_slice(b"BAAD");
    recs.push((122, unreadable));
}

/// `fan` (90) to record 94: each directory lists the next one several times, and the last lists
/// eight reparse points. No loop, but 5 * 5 * 8 * 8 * 8 = 12,800 entries to skip.
fn fan_fixture(recs: &mut Vec<(u64, Vec<u8>)>) {
    for (level, names) in (0..).zip([5, 5, 8, 8, 8]) {
        let dir = 90 + level;
        let entries: Vec<Vec<u8>> = (0..names)
            .map(|i| {
                let flags = if level == 4 { 0x400 } else { 0 };
                entry_units(dir, &u16s(&format!("e{i}")), dir + 1, 1, flags)
            })
            .collect();
        recs.push((dir, dir_record(&entries)));
    }
    recs.push((95, file(&[resident(0x80, "", b"")])));
}

/// - `stale` (80): `old.txt`, whose record (81) has sequence 2 while the entry says 1, and `ok.txt`;
/// - `free` (82): `freed.txt`, whose record (83) is not in use, and `ok.txt`;
/// - `DOSONL~1.TXT` (84): a DOS name in the root, and a Win32 name with its DOS twin in `docs`;
/// - `LONE~1.TXT` (85): a DOS name and no other.
fn gap_fixtures(root_entries: &mut Vec<Vec<u8>>, recs: &mut Vec<(u64, Vec<u8>)>) {
    let text = |body: &str| file(&[resident(0x80, "", body.as_bytes())]);
    for (dir, name, child, target) in [
        (80u64, "stale", "old.txt", 81u64),
        (82, "free", "freed.txt", 83),
    ] {
        root_entries.push(entry(5, name, dir, 1));
        recs.push((
            dir,
            dir_record(&[entry(dir, child, target, 1), entry(dir, "ok.txt", 9, 1)]),
        ));
    }
    let mut reused = text("another file now");
    put16(&mut reused, 16, 2);
    recs.push((81, reused));
    let mut freed = text("deleted");
    put16(&mut freed, 22, 0);
    recs.push((83, freed));
    root_entries.push(entry(5, "DOSONL~1.TXT", 84, 2));
    recs.push((
        84,
        file(&[
            link(5, "DOSONL~1.TXT", 2, 1),
            link(8, "other.txt", 1, 2),
            link(8, "OTHER~1.TXT", 2, 3),
            resident(0x80, "", b"dos"),
        ]),
    ));
    root_entries.push(entry(5, "LONE~1.TXT", 85, 2));
    recs.push((
        85,
        file(&[link(5, "LONE~1.TXT", 2, 1), resident(0x80, "", b"lone")]),
    ));
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A file in the temp directory, removed when dropped.
pub struct TempFile(PathBuf);

impl TempFile {
    /// Write `bytes` to a new uniquely named file.
    pub fn new(bytes: &[u8]) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("ntfskit-cli-test-{}-{n}.img", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }

    pub fn arg(&self) -> &str {
        self.0.to_str().unwrap()
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// What a run of the binary did.
pub struct Run {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Run {
    pub fn out(&self) -> String {
        String::from_utf8(self.stdout.clone()).unwrap()
    }
}

/// Run the built `ntfskit` binary with `args`.
// Also compiled into the unit tests of `facts.rs`, which never call it.
#[allow(clippy::option_env_unwrap)]
pub fn run(args: &[&str]) -> Run {
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new(
        option_env!("CARGO_BIN_EXE_ntfskit").expect("only integration tests run the binary"),
    )
    .args(args)
    .output()
    .unwrap();
    Run {
        code: status.code().unwrap(),
        stdout,
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    }
}

/// A directory in the temp directory, removed with everything in it when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("ntfskit-cli-test-{}-{n}.dir", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The path of `name` below this directory, as an argument.
    pub fn join(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }

    /// Every entry below this directory, as `/`-separated relative paths (directories end in `/`).
    pub fn listing(&self) -> Vec<String> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().to_string_lossy().into_owned();
                let rel = format!("{prefix}{name}");
                if entry.file_type().unwrap().is_dir() {
                    out.push(format!("{rel}/"));
                    walk(&entry.path(), &format!("{rel}/"), out);
                } else {
                    out.push(rel);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.0, "", &mut out);
        out.sort();
        out
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
