//! What happens when the caller's [`ByteSource`] misbehaves: bad sectors, and a source whose `len`
//! disagrees with the bytes it serves. Every call must hand back the source's error (or the report
//! state that carries it), never success built from bytes that were not delivered.
//!
//! **A short read cannot be expressed.** `read_at` returns `Result<(), Error>` and the trait says
//! the whole buffer is filled or an error is returned. A source that under-fills and returns `Ok`
//! breaks that contract and the library cannot detect it, so there is no test of it. What a source
//! can do is fill part of the buffer and then fail: [`Faulty`] scribbles on the buffer before every
//! injected error.
//!
//! Every image is **derived** (`tests/common`, `tests/volimg`), not a capture.

mod common;
mod volimg;

use std::cell::{Cell, RefCell};
use std::fmt::Debug;
use std::ops::Range;

use ntfskit::attr::AttrType;
use ntfskit::boot::BootSector;
use ntfskit::dir::{self, DirIndex, Directory};
use ntfskit::path::{self, UpCase};
use ntfskit::record::FileReference;
use ntfskit::volume::{MirrorState, Stream, Volume};
use ntfskit::{ByteSource, Error};

const C: usize = common::CLUSTER;
const SECTOR: usize = 512;

/// A source over `data` that fails some reads.
struct Faulty {
    data: Vec<u8>,
    /// What `len` reports, which need not be `data.len()`.
    claimed: u64,
    /// Reads that overlap one of these byte ranges fail with [`Error::Source`].
    bad: RefCell<Vec<Range<u64>>>,
    /// The read with this ordinal (from 0) fails with [`Error::Source`].
    fail_call: Option<usize>,
    calls: Cell<usize>,
    failed: Cell<usize>,
}

impl Faulty {
    fn new(data: &[u8]) -> Self {
        Self {
            data: data.to_vec(),
            claimed: data.len() as u64,
            bad: RefCell::new(Vec::new()),
            fail_call: None,
            calls: Cell::new(0),
            failed: Cell::new(0),
        }
    }

    /// Make the 512-byte sector holding byte `at` unreadable.
    fn spoil(&self, at: usize) {
        let start = (at - at % SECTOR) as u64;
        self.bad.borrow_mut().push(start..start + SECTOR as u64);
    }

    fn heal(&self) {
        self.bad.borrow_mut().clear();
    }
}

impl ByteSource for Faulty {
    fn len(&self) -> u64 {
        self.claimed
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        let call = self.calls.get();
        self.calls.set(call + 1);
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(Error::Truncated)?;
        let bad = self
            .bad
            .borrow()
            .iter()
            .any(|r| offset < r.end && r.start < end);
        if bad || self.fail_call == Some(call) {
            // A partial transfer followed by a failure: none of this may reach a result.
            buf.fill(0xEE);
            self.failed.set(self.failed.get() + 1);
            return Err(Error::Source);
        }
        if end > self.data.len() as u64 {
            return Err(Error::Truncated);
        }
        let start = usize::try_from(offset).map_err(|_| Error::Truncated)?;
        buf.copy_from_slice(&self.data[start..start + buf.len()]);
        Ok(())
    }
}

/// The byte offset of MFT record `n` in the `common` images and in the path image.
fn rec(n: u64) -> usize {
    common::MFT_LCN * C + usize::try_from(n).unwrap() * 1024
}
fn path_rec(n: u64) -> usize {
    100 * C + usize::try_from(n).unwrap() * 1024
}

fn read_all<S: ByteSource>(vol: &Volume<S>, stream: &Stream) -> Result<Vec<u8>, Error> {
    read_range(vol, stream, 0, usize::try_from(stream.size()).unwrap())
}

fn read_range<S: ByteSource>(
    vol: &Volume<S>,
    stream: &Stream,
    at: u64,
    len: usize,
) -> Result<Vec<u8>, Error> {
    let mut buf = vec![0x5Au8; len];
    stream.read_at(vol.source(), at, &mut buf)?;
    Ok(buf)
}

fn data_of<S: ByteSource>(vol: &Volume<S>, index: u64) -> Result<Vec<u8>, Error> {
    read_all(vol, &vol.stream_of(index, AttrType::Data, "")?.unwrap())
}

fn units(name: &str) -> Vec<u16> {
    name.encode_utf16().collect()
}

/// Run `op` on a healthy source, then once more per read it made with exactly that read failing:
/// each run must return [`Error::Source`].
fn every_read_surfaces<T: PartialEq + Debug>(
    what: &str,
    image: &[u8],
    op: impl Fn(&Faulty) -> Result<T, Error>,
) {
    let healthy = Faulty::new(image);
    let expected = op(&healthy);
    assert!(expected.is_ok(), "{what}: healthy run: {expected:?}");
    let reads = healthy.calls.get();
    assert!(reads > 0, "{what}: no read to fail");
    for n in 0..reads {
        let mut source = Faulty::new(image);
        source.fail_call = Some(n);
        let got = op(&source);
        assert_eq!(source.failed.get(), 1, "{what}: read {n} was not made");
        assert_eq!(
            got.err(),
            Some(Error::Source),
            "{what}: read {n} of {reads}"
        );
    }
}

// ---- Every read of every public path -----------------------------------------------------------

#[test]
fn every_read_of_the_record_and_stream_calls_surfaces() {
    let plain = common::image();
    every_read_surfaces("open and read_record", &plain, |s| {
        Volume::open(s)?.read_record(2)
    });
    every_read_surfaces("stream", &plain, |s| {
        let vol = Volume::open(s)?;
        let record = vol.read_record(2)?;
        read_all(&vol, &vol.stream(&record, AttrType::Data, "")?.unwrap())
    });
    every_read_surfaces("stream_of_ref", &plain, |s| {
        let vol = Volume::open(s)?;
        let reference = FileReference::new(2, 1)?;
        read_all(
            &vol,
            &vol.stream_of_ref(reference, AttrType::Data, "")?.unwrap(),
        )
    });
    for list_nonresident in [false, true] {
        let img = common::list_image(&common::ListCfg {
            list_nonresident,
            ..common::ListCfg::default()
        });
        every_read_surfaces("stream_of through a list", &img, |s| {
            data_of(&Volume::open(s)?, common::LIST_BASE)
        });
    }
    let compressed = volimg::compressed_image(&volimg::CompCfg::default());
    every_read_surfaces("compressed stream", &compressed, |s| {
        data_of(&Volume::open(s)?, volimg::COMPRESSED_RECORD)
    });
    let info = volimg::image_with_volume_record(&[common::resident(
        0x70,
        "",
        &volimg::volume_information(3, 1, 1),
    )]);
    every_read_surfaces("volume_info", &info, |s| Volume::open(s)?.volume_info());
    every_read_surfaces("volume_flags", &info, |s| Volume::open(s)?.volume_flags());
    every_read_surfaces("is_dirty", &info, |s| Volume::open(s)?.is_dirty());
}

#[test]
fn every_read_of_the_directory_and_path_calls_surfaces() {
    let dirs = common::dir_image();
    for index in [common::BRANCH_DIR, common::SECTOR_DIR] {
        every_read_surfaces("dir::list", &dirs, |s| dir::list(&Volume::open(s)?, index));
    }
    every_read_surfaces("lookup", &dirs, |s| {
        let vol = Volume::open(s)?;
        Directory::open(&vol, common::BRANCH_DIR)?.lookup(&units("zzz"))
    });
    every_read_surfaces("lookup_with", &dirs, |s| {
        let vol = Volume::open(s)?;
        Directory::open(&vol, common::BRANCH_DIR)?.lookup_with(&units("eee"), Ord::cmp)
    });
    let paths = common::path_image();
    every_read_surfaces("UpCase::load", &paths, |s| UpCase::load(&Volume::open(s)?));
    let upcase = UpCase::ascii();
    let file = r"\Windows\System32\config\SYSTEM";
    every_read_surfaces("resolve", &paths, |s| {
        path::resolve(&Volume::open(s)?, &upcase, file)
    });
    every_read_surfaces("read_file", &paths, |s| {
        path::read_file(&Volume::open(s)?, &upcase, file, 1 << 20)
    });
    // A name that is not there is `Ok(None)` only when every read worked.
    every_read_surfaces("resolve a missing name", &paths, |s| {
        path::resolve(&Volume::open(s)?, &upcase, r"\Windows\nope")
    });
    every_read_surfaces("lookup_fast and lookup_scan", &paths, |s| {
        let vol = Volume::open(s)?;
        let root = Directory::open(&vol, path::ROOT_RECORD)?;
        let name = units("windows");
        Ok((
            path::lookup_fast(&root, &upcase, &name)?,
            path::lookup_scan(&root, &upcase, &name)?,
            path::lookup(&root, &upcase, &name)?,
        ))
    });
}

// ---- Bad sectors at chosen places --------------------------------------------------------------

#[test]
fn a_bad_boot_sector_fails_open() {
    let source = Faulty::new(&common::image());
    source.spoil(0);
    assert_eq!(BootSector::read(&source), Err(Error::Source));
    assert_eq!(Volume::open(&source).err(), Some(Error::Source));
}

#[test]
fn a_bad_mft_sector_loses_only_its_record() {
    let img = common::image();
    let source = Faulty::new(&img);
    source.spoil(rec(0));
    assert_eq!(Volume::open(&source).err(), Some(Error::Source));

    source.heal();
    let vol = Volume::open(&source).unwrap();
    // The second sector of record 2: its header and attributes are readable, the record is not.
    source.spoil(rec(2) + SECTOR);
    assert_eq!(vol.read_record(2).err(), Some(Error::Source));
    assert_eq!(
        vol.stream_of(2, AttrType::Data, "").err(),
        Some(Error::Source)
    );
    let reference = FileReference::new(2, 1).unwrap();
    assert_eq!(
        vol.stream_of_ref(reference, AttrType::Data, "").err(),
        Some(Error::Source)
    );
    assert_eq!(data_of(&vol, 1).unwrap(), b"hello hive");
    assert_eq!(data_of(&vol, 3).unwrap(), b"main");
}

#[test]
fn a_bad_data_sector_fails_the_reads_that_need_it_and_no_others() {
    let img = common::image();
    let expected = common::expected_stream_two(&img);
    let source = Faulty::new(&img);
    let vol = Volume::open(&source).unwrap();
    let stream = vol.stream_of(2, AttrType::Data, "").unwrap().unwrap();

    source.spoil(17 * C);
    assert_eq!(read_all(&vol, &stream), Err(Error::Source));
    // The bytes before the bad sector are fine, one byte into it is not.
    assert_eq!(read_range(&vol, &stream, 0, C).unwrap(), expected[..C]);
    assert_eq!(read_range(&vol, &stream, 0, C + 1), Err(Error::Source));

    // The second sector of cluster 20 lies past the initialized size (428 bytes into it) and the
    // third cluster of the stream is sparse: neither is read, so neither can fail.
    source.heal();
    source.spoil(20 * C + SECTOR);
    assert_eq!(read_all(&vol, &stream).unwrap(), expected);
    source.spoil(20 * C);
    assert_eq!(read_all(&vol, &stream), Err(Error::Source));
    assert_eq!(read_range(&vol, &stream, 2048, 1024).unwrap(), [0u8; 1024]);
}

#[test]
fn a_bad_sector_in_an_extension_record_never_yields_a_partial_stream() {
    for list_nonresident in [false, true] {
        let img = common::list_image(&common::ListCfg {
            list_nonresident,
            ..common::ListCfg::default()
        });
        let expected = common::expected_list_stream(&img);
        let source = Faulty::new(&img);
        let vol = Volume::open(&source).unwrap();

        source.spoil(rec(common::LIST_EXT));
        assert_eq!(
            vol.stream_of(common::LIST_BASE, AttrType::Data, "").err(),
            Some(Error::Source)
        );
        assert_eq!(
            vol.stream_of_units(common::LIST_BASE, AttrType::Data, &[])
                .err(),
            Some(Error::Source)
        );
        source.heal();
        if list_nonresident {
            source.spoil(40 * C);
            assert_eq!(
                vol.stream_of(common::LIST_BASE, AttrType::Data, "").err(),
                Some(Error::Source)
            );
            source.heal();
        }
        // Data of the extent the extension record describes.
        source.spoil(31 * C);
        let stream = vol
            .stream_of(common::LIST_BASE, AttrType::Data, "")
            .unwrap()
            .unwrap();
        assert_eq!(read_all(&vol, &stream), Err(Error::Source));
        assert_eq!(
            read_range(&vol, &stream, 0, 2 * C).unwrap(),
            expected[..2 * C]
        );
    }
}

#[test]
fn a_bad_index_record_is_an_error_not_a_shorter_directory() {
    let source = Faulty::new(&common::dir_image());
    let vol = Volume::open(&source).unwrap();
    let directory = Directory::open(&vol, common::BRANCH_DIR).unwrap();
    // The node at VCN 4 ("ddd", "eee", "kkk").
    source.spoil((common::BRANCH_ALLOC_LCN + 4) * C);

    let index = directory.index().unwrap();
    let mut walk = index.walk().unwrap();
    for name in ["aaa", "bbb", "ccc"] {
        let entry = walk.next().unwrap().unwrap();
        assert_eq!(entry.file_name().unwrap().name.to_string_lossy(), name);
    }
    assert_eq!(walk.next(), Some(Err(Error::Source)));
    assert_eq!(walk.next(), None);

    assert_eq!(directory.list(), Err(Error::Source));
    assert_eq!(dir::list(&vol, common::BRANCH_DIR), Err(Error::Source));
    assert_eq!(directory.lookup(&units("zzz")), Err(Error::Source));
    assert_eq!(directory.lookup(&units("nope")), Err(Error::Source));
    assert_eq!(
        directory.lookup_with(&units("eee"), Ord::cmp),
        Err(Error::Source)
    );
    // Lookups that never need the node still answer.
    assert!(directory.lookup(&units("aaa")).unwrap().is_some());
    assert!(
        directory
            .lookup_with(&units("mmm"), Ord::cmp)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_bad_sector_in_a_non_resident_index_root_fails_open() {
    let entries = [
        common::index_entry(7, Some(&common::file_name_key(1, "alpha")), None),
        common::index_entry(0, None, None),
    ];
    let value = common::index_root_value(4096, 4, &entries);
    let len = value.len() as u64;
    let root = common::nonresident_named(0x90, "$I30", &[0x11, 0x01, 60, 0x00], 0, 1024, len, len);
    let mut img = common::image();
    img[rec(1)..rec(2)].copy_from_slice(&common::dir_record(&[root]));
    img[60 * C..60 * C + value.len()].copy_from_slice(&value);

    let source = Faulty::new(&img);
    let vol = Volume::open(&source).unwrap();
    assert_eq!(dir::list(&vol, 1).unwrap().len(), 1);
    source.spoil(60 * C);
    assert_eq!(Directory::open(&vol, 1).err(), Some(Error::Source));
}

#[test]
fn a_bad_sector_in_upcase_fails_the_load() {
    let source = Faulty::new(&common::path_image());
    let vol = Volume::open(&source).unwrap();
    // The middle of the table (clusters 140 to 267), then its record.
    source.spoil(200 * C);
    assert_eq!(UpCase::load(&vol), Err(Error::Source));
    source.heal();
    source.spoil(path_rec(common::p::UPCASE));
    assert_eq!(UpCase::load(&vol), Err(Error::Source));
}

#[test]
fn a_bad_record_on_a_path_is_an_error_not_a_missing_file() {
    let source = Faulty::new(&common::path_image());
    let vol = Volume::open(&source).unwrap();
    let upcase = UpCase::ascii();
    let file = r"\Windows\System32\config\SYSTEM";
    for record in [
        path::ROOT_RECORD,
        common::p::WINDOWS,
        common::p::SYSTEM32,
        common::p::CONFIG,
        common::p::SYSTEM,
    ] {
        source.heal();
        source.spoil(path_rec(record));
        assert_eq!(
            path::resolve(&vol, &upcase, file),
            Err(Error::Source),
            "record {record}"
        );
        assert_eq!(
            path::read_file(&vol, &upcase, file, 1 << 20),
            Err(Error::Source),
            "record {record}"
        );
    }
}

#[test]
fn a_bad_attribute_list_does_not_let_a_reparse_point_through() {
    let mut list = common::list_entry(0x80, 0, common::fileref(common::p::WITH_ATTR, 1), 0, "");
    list.extend(common::list_entry(
        0xC0,
        0,
        common::fileref(common::REPARSE_EXT, 1),
        0,
        "",
    ));
    let len = list.len() as u64;
    let run = [0x21, 0x01, 0x18, 0x01, 0x00]; // one cluster at 280
    let attribute = common::nonresident(0x20, &run, 0, 1024, len, len);
    let img = common::reparse_list_image(attribute, &list);
    let source = Faulty::new(&img);
    let vol = Volume::open(&source).unwrap();
    let upcase = UpCase::ascii();
    assert_eq!(
        path::resolve(&vol, &upcase, r"\Misc\Linkb"),
        Err(Error::Unsupported("reparse point"))
    );
    source.spoil(common::REPARSE_LIST_LCN * C);
    assert_eq!(
        path::resolve(&vol, &upcase, r"\Misc\Linkb"),
        Err(Error::Source)
    );
}

#[test]
fn a_bad_sector_in_a_compressed_unit_fails_that_unit_only() {
    let img = volimg::compressed_image(&volimg::CompCfg::default());
    let expected = volimg::expected_compressed(&img);
    let unit = volimg::UNIT_BYTES;
    let source = Faulty::new(&img);
    let vol = Volume::open(&source).unwrap();
    let stream = vol
        .stream_of(volimg::COMPRESSED_RECORD, AttrType::Data, "")
        .unwrap()
        .unwrap();
    let at = |n: usize| (n * unit) as u64;

    // The second stored cluster of the LZNT1 unit 0, although the first bytes decode without it.
    source.spoil(61 * C);
    assert_eq!(read_range(&vol, &stream, 0, 10), Err(Error::Source));
    assert_eq!(read_all(&vol, &stream), Err(Error::Source));
    assert_eq!(
        read_range(&vol, &stream, at(1), 3 * unit).unwrap(),
        expected[unit..]
    );
    // A cluster of the raw unit 1: only reads that reach it fail.
    source.heal();
    source.spoil(72 * C);
    assert_eq!(
        read_range(&vol, &stream, at(1), 2 * C).unwrap(),
        expected[unit..unit + 2 * C]
    );
    assert_eq!(
        read_range(&vol, &stream, at(1), 2 * C + 1),
        Err(Error::Source)
    );
    // The sparse unit 2 needs no read at all.
    let before = source.calls.get();
    assert_eq!(
        read_range(&vol, &stream, at(2), unit).unwrap(),
        vec![0; unit]
    );
    assert_eq!(source.calls.get(), before);
}

#[test]
fn a_volume_record_that_cannot_be_read_reports_no_flags() {
    let img = volimg::image_with_volume_record(&[common::resident(
        0x70,
        "",
        &volimg::volume_information(3, 1, 0),
    )]);
    let source = Faulty::new(&img);
    let vol = Volume::open(&source).unwrap();
    source.spoil(rec(3));
    assert_eq!(vol.volume_info(), Err(Error::Source));
    assert_eq!(vol.volume_flags(), Err(Error::Source));
    assert_eq!(vol.is_dirty(), Err(Error::Source));
}

#[test]
fn mirror_report_names_the_copy_that_could_not_be_read() {
    let img = volimg::mirror_image();
    let source = Faulty::new(&img);
    let vol = Volume::open(&source).unwrap();
    let mirror = volimg::MIRROR_LCN * C;
    source.spoil(mirror + 1024);
    source.spoil(rec(2));
    let report = vol.mirror_report();
    assert_eq!(
        report.states(),
        [
            MirrorState::Same,
            MirrorState::MirrorUnreadable(Error::Source),
            MirrorState::MftUnreadable(Error::Source),
            MirrorState::Same,
        ]
    );
    assert!(!report.differs());

    // Each read the report makes (`$MFT` then mirror, record by record), failed alone, marks
    // exactly that record and copy.
    source.heal();
    let opened = source.calls.get();
    Volume::open(&source).unwrap();
    let open_reads = source.calls.get() - opened;
    let before = source.calls.get();
    let healthy = vol.mirror_report();
    assert_eq!(healthy.states(), vec![MirrorState::Same; 4]);
    let reads = source.calls.get() - before;
    assert_eq!(reads, 8);
    for n in 0..reads {
        let mut one = Faulty::new(&img);
        one.fail_call = Some(open_reads + n);
        let vol = Volume::open(&one).unwrap();
        let mut want = healthy.states().to_vec();
        want[n / 2] = if n % 2 == 0 {
            MirrorState::MftUnreadable(Error::Source)
        } else {
            MirrorState::MirrorUnreadable(Error::Source)
        };
        assert_eq!(vol.mirror_report().states(), want, "read {n}");
    }
}

#[test]
fn a_failed_read_leaves_the_volume_usable() {
    let img = common::image();
    let expected = common::expected_stream_two(&img);
    let source = Faulty::new(&img);
    let vol = Volume::open(&source).unwrap();
    source.spoil(rec(2));
    assert_eq!(data_of(&vol, 2), Err(Error::Source));
    source.heal();
    assert_eq!(data_of(&vol, 2).unwrap(), expected);
    source.spoil(16 * C);
    assert_eq!(data_of(&vol, 2), Err(Error::Source));
    source.heal();
    assert_eq!(data_of(&vol, 2).unwrap(), expected);
}

// ---- A `len` that disagrees with what `read_at` serves ------------------------------------------

/// An image cut at `cut` bytes whose source still reports the whole length.
fn truncated(image: &[u8], cut: usize) -> Faulty {
    let mut source = Faulty::new(&image[..cut]);
    source.claimed = image.len() as u64;
    source
}

#[test]
fn a_truncated_image_that_reports_its_full_length_fails_with_truncated() {
    // Data: cut inside cluster 17.
    let img = common::image();
    let source = truncated(&img, 17 * C + 100);
    let vol = Volume::open(&source).unwrap();
    let stream = vol.stream_of(2, AttrType::Data, "").unwrap().unwrap();
    assert_eq!(read_all(&vol, &stream), Err(Error::Truncated));
    assert_eq!(
        read_range(&vol, &stream, C as u64, 101),
        Err(Error::Truncated)
    );
    assert_eq!(
        read_range(&vol, &stream, C as u64, 100).unwrap(),
        img[17 * C..17 * C + 100]
    );

    // The `$MFT`: cut after record 1.
    let source = truncated(&img, rec(2) + 600);
    let vol = Volume::open(&source).unwrap();
    assert_eq!(vol.read_record(2).err(), Some(Error::Truncated));
    assert_eq!(data_of(&vol, 1).unwrap(), b"hello hive");

    // An index allocation: cut inside the last node.
    let dirs = common::dir_image();
    let source = truncated(&dirs, (common::BRANCH_ALLOC_LCN + 8) * C + 100);
    let vol = Volume::open(&source).unwrap();
    assert_eq!(dir::list(&vol, common::BRANCH_DIR), Err(Error::Truncated));

    // `$UpCase` and a path: cut inside the table, and before a directory record.
    let paths = common::path_image();
    let source = truncated(&paths, 200 * C);
    let vol = Volume::open(&source).unwrap();
    assert_eq!(UpCase::load(&vol), Err(Error::Truncated));
    let source = truncated(&paths, path_rec(common::p::CONFIG));
    let vol = Volume::open(&source).unwrap();
    assert_eq!(
        path::read_file(
            &vol,
            &UpCase::ascii(),
            r"\Windows\System32\config\SYSTEM",
            1 << 20
        ),
        Err(Error::Truncated)
    );

    // A compressed stream: cut inside the raw unit.
    let img = volimg::compressed_image(&volimg::CompCfg::default());
    let source = truncated(&img, 72 * C);
    let vol = Volume::open(&source).unwrap();
    assert_eq!(
        data_of(&vol, volimg::COMPRESSED_RECORD),
        Err(Error::Truncated)
    );

    // The mirror: cut after its first record.
    let img = volimg::mirror_image();
    let source = truncated(&img, volimg::MIRROR_LCN * C + 1024);
    let vol = Volume::open(&source).unwrap();
    let unreadable = MirrorState::MirrorUnreadable(Error::Truncated);
    assert_eq!(
        vol.mirror_report().states(),
        [
            MirrorState::Same,
            unreadable.clone(),
            unreadable.clone(),
            unreadable
        ]
    );
}

#[test]
fn a_length_shorter_than_the_volume_is_refused_even_if_the_bytes_are_there() {
    let img = common::image();
    let mut source = Faulty::new(&img);
    // The boot sector declares 256 sectors of 512 bytes: the whole image.
    source.claimed = img.len() as u64 - 1;
    assert_eq!(BootSector::read(&source), Err(Error::Truncated));
    assert_eq!(Volume::open(&source).err(), Some(Error::Truncated));
    source.claimed = img.len() as u64 + 1;
    assert!(Volume::open(&source).is_ok());
}

#[test]
fn a_caller_allocation_whose_length_disagrees_is_refused() {
    let root = common::index_root_value(4096, 1, &[common::index_entry(0, None, Some(0))]);
    let node = common::indx_record(
        0,
        4096,
        &[
            common::index_entry(7, Some(&common::file_name_key(5, "alpha")), None),
            common::index_entry(0, None, None),
        ],
    );
    let list = |source: &Faulty| {
        DirIndex::new(&root, Some(source), 4096)?
            .walk()?
            .collect::<Result<Vec<_>, _>>()
    };
    assert_eq!(list(&Faulty::new(&node)).unwrap().len(), 1);

    // Longer than what it serves: the source's own error.
    let mut source = Faulty::new(&node[..2048]);
    source.claimed = 4096;
    assert_eq!(list(&source), Err(Error::Truncated));

    // Shorter than what it would serve: refused on `len`, without a read.
    let mut source = Faulty::new(&node);
    source.claimed = 4095;
    assert_eq!(
        list(&source),
        Err(Error::Corrupt("sub-node VCN outside the allocation"))
    );
    assert_eq!(source.calls.get(), 0);
}
