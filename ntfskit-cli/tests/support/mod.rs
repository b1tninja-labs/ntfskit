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
//! - with [`Opts::deep`]: a chain of that many directories `d` below the root, then `leaf.txt`.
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
    recs.push((root, dir_record(&root_entries)));
    for (i, rec) in &recs {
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
pub fn run(args: &[&str]) -> Run {
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new(env!("CARGO_BIN_EXE_ntfskit"))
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
