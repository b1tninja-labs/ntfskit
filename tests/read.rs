//! Tests for the `read` rows of `ROADMAP.md`. Images are **derived** (see `tests/common`), not real.

mod common;
mod volimg;

use ntfskit::attr::AttrType;
use ntfskit::volume::{ExtentKind, Stream, Volume};

fn volume(img: &[u8]) -> Volume<&[u8]> {
    Volume::open(img).unwrap()
}

/// A resident `$DATA` carrying the compressed or sparse flag is read as stored: a resident value
/// is never decompressed (see the note on `compressed_resident_is_corrupt` in `tests/attr.rs`).
#[test]
fn resident_stream_with_the_compressed_flag_reads_its_bytes() {
    for flags in [0x0001u16, 0x8000] {
        let mut a = common::resident(0x80, "", b"stored as is");
        a[12..14].copy_from_slice(&flags.to_le_bytes());
        let img = volimg::image_with_volume_record(&[a]);
        let vol = volume(&img);
        let stream = vol
            .stream_of(volimg::VOLUME_RECORD as u64, AttrType::Data, "")
            .unwrap()
            .unwrap();
        let mut b = vec![0u8; 12];
        stream.read_at(vol.source(), 0, &mut b).unwrap();
        assert_eq!(&b, b"stored as is", "{flags:#x}");
    }
}

#[test]
fn resident_stream_reads() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(3).unwrap();
    let main = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    let ads = vol.stream(&rec, AttrType::Data, "ads").unwrap().unwrap();
    assert_eq!((main.size(), ads.size()), (4, 3));
    let mut b = [0u8; 2];
    main.read_at(vol.source(), 1, &mut b).unwrap();
    assert_eq!(&b, b"ai");
    let mut c = [0u8; 3];
    ads.read_at(vol.source(), 0, &mut c).unwrap();
    assert_eq!(&c, b"alt");
    assert!(vol.stream(&rec, AttrType::Data, "nope").unwrap().is_none());
}

#[test]
fn nonresident_stream_reads_through_runs() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(2).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    assert_eq!(s.size(), 4096);
    // A read straddling the end of cluster 1 (data) and the start of cluster 2 (sparse).
    let mut b = vec![0u8; 100];
    s.read_at(vol.source(), 1990, &mut b).unwrap();
    let want = common::expected_stream_two(&img);
    assert_eq!(b[..], want[1990..2090]);
    assert!(b[58..].iter().all(|&x| x == 0));
}

#[test]
fn sparse_and_uninitialized_read_as_zero() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(2).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    let mut all = vec![0xAAu8; 4096];
    s.read_at(vol.source(), 0, &mut all).unwrap();
    assert_eq!(all, common::expected_stream_two(&img));
    // The tail of the last cluster lies past the initialized size (3,500) yet its disk bytes are
    // non-zero, so zeros here prove the initialized size is honoured.
    assert_ne!(img[20 * common::CLUSTER + 600], 0);
    assert!(all[3500..].iter().all(|&x| x == 0));
}

#[test]
fn read_past_end_is_an_error() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(2).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    let mut b = [0u8; 2];
    let past = ntfskit::Error::Invalid("read past the end of the stream");
    assert_eq!(s.read_at(vol.source(), 4095, &mut b), Err(past));
    assert!(s.read_at(vol.source(), u64::MAX, &mut b).is_err());
    let mut empty = [0u8; 0];
    assert!(s.read_at(vol.source(), 4096, &mut empty).is_ok());
}

/// Put `rec` (a 1,024-byte record) in MFT slot `index` of `img`.
fn put_record(img: &mut [u8], index: usize, rec: &[u8]) {
    let at = common::MFT_LCN * common::CLUSTER + index * 1024;
    img[at..at + 1024].copy_from_slice(rec);
}

fn extent_list(s: &Stream, offset: u64, len: u64) -> Vec<(u64, u64, ExtentKind)> {
    s.extents(offset, len)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (e.offset, e.len, e.kind)
        })
        .collect()
}

#[test]
fn huge_hole_is_one_extent() {
    // 2^40 sparse clusters of 1,024 bytes: 2^50 bytes from a 128 KiB image.
    let runs = [0x06, 0, 0, 0, 0, 0, 1, 0x00];
    let attr = common::nonresident(0x80, &runs, (1 << 40) - 1, 1 << 50, 1 << 50, 0);
    let mut img = common::image();
    put_record(&mut img, 4, &common::record(&[attr], true));
    let vol = volume(&img);
    let rec = vol.read_record(4).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    assert_eq!(s.size(), 1 << 50);
    assert_eq!(
        extent_list(&s, 0, 1 << 50),
        vec![(0, 1 << 50, ExtentKind::Zero)]
    );
    assert_eq!(
        extent_list(&s, 12_345, (1 << 49) + 7),
        vec![(12_345, (1 << 49) + 7, ExtentKind::Zero)]
    );
    // And a read from the far end through a small buffer is zeros.
    let mut b = [0xAAu8; 64];
    s.read_at(vol.source(), (1 << 50) - 64, &mut b).unwrap();
    assert_eq!(b, [0u8; 64]);
}

#[test]
fn extents_tile_the_range_in_order() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(2).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    let c = common::CLUSTER as u64;
    // Clusters 16 and 17 data, a sparse cluster, cluster 20 initialized up to 428 bytes.
    assert_eq!(
        extent_list(&s, 0, 4096),
        vec![
            (0, 2048, ExtentKind::Data { lcn_offset: 16 * c }),
            (2048, 1024, ExtentKind::Zero),
            (3072, 428, ExtentKind::Data { lcn_offset: 20 * c }),
            (3500, 596, ExtentKind::Zero),
        ]
    );
    // A range that starts and ends inside extents.
    assert_eq!(
        extent_list(&s, 1990, 100),
        vec![
            (
                1990,
                58,
                ExtentKind::Data {
                    lcn_offset: 16 * c + 1990
                }
            ),
            (2048, 42, ExtentKind::Zero),
        ]
    );
    assert_eq!(extent_list(&s, 4096, 0).len(), 0);
    assert_eq!(extent_list(&s, 100, 0).len(), 0);
    assert!(matches!(
        s.extents(4095, 2),
        Err(ntfskit::Error::Invalid(_))
    ));
    assert!(s.extents(u64::MAX, 2).is_err());
}

#[test]
fn read_at_equals_the_extents() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(2).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    for (offset, len) in [
        (0u64, 4096usize),
        (1, 4094),
        (1990, 100),
        (3499, 3),
        (2047, 2),
    ] {
        let mut out = vec![0xCCu8; len];
        for e in s.extents(offset, len as u64).unwrap() {
            let e = e.unwrap();
            let at = usize::try_from(e.offset - offset).unwrap();
            let n = usize::try_from(e.len).unwrap();
            match e.kind {
                ExtentKind::Zero => out[at..at + n].fill(0),
                ExtentKind::Data { lcn_offset } => {
                    let from = usize::try_from(lcn_offset).unwrap();
                    out[at..at + n].copy_from_slice(&img[from..from + n]);
                }
                ExtentKind::Resident { .. } => panic!("non-resident stream"),
            }
        }
        let mut want = vec![0u8; len];
        s.read_at(vol.source(), offset, &mut want).unwrap();
        assert_eq!(out, want, "{offset}+{len}");
    }
}

#[test]
fn resident_streams_are_one_resident_extent() {
    let img = common::image();
    let vol = volume(&img);
    let rec = vol.read_record(1).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    assert_eq!(
        extent_list(&s, 6, 4),
        vec![(6, 4, ExtentKind::Resident { start: 6 })]
    );
}

#[test]
fn contiguous_data_runs_merge_and_separate_ones_do_not() {
    // Two runs, cluster 16 then 17 (offset +1): one extent. Then 20 (offset +3): another.
    let runs = [0x11, 0x01, 0x10, 0x11, 0x01, 0x01, 0x11, 0x01, 0x03, 0x00];
    let attr = common::nonresident(0x80, &runs, 2, 3072, 3072, 3072);
    let mut img = common::image();
    put_record(&mut img, 4, &common::record(&[attr], true));
    let vol = volume(&img);
    let rec = vol.read_record(4).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    let c = common::CLUSTER as u64;
    assert_eq!(
        extent_list(&s, 0, 3072),
        vec![
            (0, 2048, ExtentKind::Data { lcn_offset: 16 * c }),
            (2048, 1024, ExtentKind::Data { lcn_offset: 20 * c }),
        ]
    );
}

#[test]
fn a_sparse_run_and_the_uninitialized_tail_are_one_zero_extent() {
    // One sparse cluster, then a stored cluster that lies wholly past the initialized size (1,024):
    // both read as zeros, so the planner reports 2,048 zero bytes in one piece.
    let runs = [0x01, 0x01, 0x11, 0x01, 0x10, 0x00];
    let attr = common::nonresident(0x80, &runs, 1, 2048, 2048, 1024);
    let mut img = common::image();
    put_record(&mut img, 4, &common::record(&[attr], true));
    let vol = volume(&img);
    let rec = vol.read_record(4).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    assert_eq!(extent_list(&s, 0, 2048), vec![(0, 2048, ExtentKind::Zero)]);
}

// ---- compressed streams ------------------------------------------------------------------------

use volimg::{CompCfg, UNIT_BYTES};

fn comp_volume(img: &[u8]) -> (Volume<&[u8]>, Stream) {
    let vol = volume(img);
    let rec = vol.read_record(volimg::COMPRESSED_RECORD).unwrap();
    let s = vol.stream(&rec, AttrType::Data, "").unwrap().unwrap();
    (vol, s)
}

fn comp_open_error(cfg: &CompCfg) -> ntfskit::Error {
    let img = volimg::compressed_image(cfg);
    let vol = volume(&img);
    let rec = vol.read_record(volimg::COMPRESSED_RECORD).unwrap();
    vol.stream(&rec, AttrType::Data, "").unwrap_err()
}

fn comp_read_error(cfg: &CompCfg, offset: u64, len: usize) -> ntfskit::Error {
    let img = volimg::compressed_image(cfg);
    let (vol, s) = comp_volume(&img);
    let mut b = vec![0u8; len];
    s.read_at(vol.source(), offset, &mut b).unwrap_err()
}

#[test]
fn compressed_unit_decodes() {
    let img = volimg::compressed_image(&CompCfg::default());
    let (vol, s) = comp_volume(&img);
    assert_eq!(s.size(), 16384);
    let want = volimg::expected_compressed(&img);
    // The [MS-XCA] 3.3 chunk, zero padded to the unit.
    assert_eq!(&want[..142], &volimg::spec_plain()[..]);
    let mut unit0 = vec![0xAAu8; UNIT_BYTES];
    s.read_at(vol.source(), 0, &mut unit0).unwrap();
    assert_eq!(unit0, want[..UNIT_BYTES]);
    // Unit 3 is an uncompressed-flag chunk inside a compressed unit.
    let mut unit3 = vec![0xAAu8; UNIT_BYTES];
    s.read_at(vol.source(), 3 * UNIT_BYTES as u64, &mut unit3)
        .unwrap();
    assert_eq!(unit3, want[3 * UNIT_BYTES..]);
    assert_eq!(&unit3[..300], &volimg::unit3_plain()[..]);
}

#[test]
fn a_full_unit_of_one_compressed_chunk_decodes() {
    let cfg = CompCfg {
        unit0: volimg::fill_chunk(b'q'),
        ..CompCfg::default()
    };
    let img = volimg::compressed_image(&cfg);
    let (vol, s) = comp_volume(&img);
    let mut unit0 = vec![0u8; UNIT_BYTES];
    s.read_at(vol.source(), 0, &mut unit0).unwrap();
    assert!(unit0.iter().all(|&b| b == b'q'));
}

#[test]
fn uncompressed_unit_passes_through() {
    let img = volimg::compressed_image(&CompCfg::default());
    let (vol, s) = comp_volume(&img);
    let c = common::CLUSTER;
    let mut unit1 = vec![0u8; UNIT_BYTES];
    s.read_at(vol.source(), UNIT_BYTES as u64, &mut unit1)
        .unwrap();
    // The bytes are the disk bytes, not a decoding of them.
    assert_eq!(unit1, img[70 * c..74 * c]);
    assert_ne!(unit1[..4], [0u8; 4]);
}

#[test]
fn sparse_unit_is_zeros() {
    let img = volimg::compressed_image(&CompCfg::default());
    let (vol, s) = comp_volume(&img);
    let mut unit2 = vec![0xAAu8; UNIT_BYTES];
    s.read_at(vol.source(), 2 * UNIT_BYTES as u64, &mut unit2)
        .unwrap();
    assert!(unit2.iter().all(|&b| b == 0));
}

#[test]
fn reads_that_straddle_units_match_one_whole_read() {
    let img = volimg::compressed_image(&CompCfg::default());
    let (vol, s) = comp_volume(&img);
    let want = volimg::expected_compressed(&img);
    let mut whole = vec![0xAAu8; want.len()];
    s.read_at(vol.source(), 0, &mut whole).unwrap();
    assert_eq!(whole, want);
    for (step, len) in [
        (997usize, 1500usize),
        (4095, 3),
        (1, 5000),
        (4090, 20),
        (1, 16384),
    ] {
        let mut at = 0usize;
        while at + len <= want.len() {
            let mut b = vec![0xAAu8; len];
            s.read_at(vol.source(), at as u64, &mut b).unwrap();
            assert_eq!(b, want[at..at + len], "at {at} len {len}");
            at += step;
        }
    }
    // Ends exactly at a unit boundary and starts exactly at one.
    let mut b = vec![0u8; 10];
    s.read_at(vol.source(), 4091, &mut b[..5]).unwrap();
    s.read_at(vol.source(), 4096, &mut b[5..]).unwrap();
    assert_eq!(b, [&want[4091..4096], &want[4096..4101]].concat());
}

#[test]
fn compressed_bytes_at_or_past_the_initialized_size_read_as_zeros() {
    // Initialized 5,000: mid unit 1 (raw). Unit 3 holds garbage that would be refused if decoded.
    let cfg = CompCfg {
        initialized: 5000,
        unit3: vec![0xFF, 0xBF],
        ..CompCfg::default()
    };
    let img = volimg::compressed_image(&cfg);
    let (vol, s) = comp_volume(&img);
    let want = volimg::expected_compressed(&img);
    let mut all = vec![0xAAu8; 16384];
    s.read_at(vol.source(), 0, &mut all).unwrap();
    assert_eq!(all[..5000], want[..5000]);
    assert!(all[5000..].iter().all(|&b| b == 0));
    // A compressed unit cut by the initialized size: unit 0 content ends at 142, init at 100.
    let cfg = CompCfg {
        initialized: 100,
        ..CompCfg::default()
    };
    let img = volimg::compressed_image(&cfg);
    let (vol, s) = comp_volume(&img);
    let mut b = vec![0xAAu8; 300];
    s.read_at(vol.source(), 0, &mut b).unwrap();
    assert_eq!(b[..100], volimg::spec_plain()[..100]);
    assert!(b[100..].iter().all(|&x| x == 0));
}

#[test]
fn a_leading_zero_chunk_header_makes_the_unit_zeros() {
    let cfg = CompCfg {
        unit0: vec![0u8; 2048],
        ..CompCfg::default()
    };
    let img = volimg::compressed_image(&cfg);
    let (vol, s) = comp_volume(&img);
    let mut b = vec![0xAAu8; UNIT_BYTES];
    s.read_at(vol.source(), 0, &mut b).unwrap();
    assert!(b.iter().all(|&x| x == 0));
}

#[test]
fn lznt1_output_overrun_is_refused() {
    // Two chunks of 4,096 bytes each in a unit of 4,096: the second one overruns the unit.
    let mut two = volimg::fill_chunk(b'a');
    two.extend(volimg::fill_chunk(b'b'));
    let cfg = CompCfg {
        unit0: two,
        ..CompCfg::default()
    };
    assert_eq!(
        comp_read_error(&cfg, 0, 16),
        ntfskit::Error::Corrupt("compressed unit decodes past the unit size")
    );
}

#[test]
fn a_truncated_chunk_is_corrupt() {
    // The header claims a 4,096-byte body; the unit stores two clusters.
    let cfg = CompCfg {
        unit0: vec![0xFF, 0xBF, 1, 2, 3],
        ..CompCfg::default()
    };
    assert_eq!(
        comp_read_error(&cfg, 0, 16),
        ntfskit::Error::Corrupt("compressed chunk runs past the unit")
    );
    // A read that touches only the other units is not affected by the damage.
    let img = volimg::compressed_image(&cfg);
    let (vol, s) = comp_volume(&img);
    let mut b = vec![0u8; 100];
    s.read_at(vol.source(), UNIT_BYTES as u64, &mut b).unwrap();
}

#[test]
fn a_bad_chunk_signature_is_corrupt() {
    let cfg = CompCfg {
        unit0: vec![0x05, 0x80, 1, 2, 3, 4, 5, 6],
        ..CompCfg::default()
    };
    assert!(matches!(
        comp_read_error(&cfg, 0, 16),
        ntfskit::Error::Corrupt(_)
    ));
}

#[test]
fn real_clusters_after_sparse_ones_in_a_unit_are_corrupt() {
    // Unit 0: two sparse clusters then two stored ones.
    let runs = vec![
        0x01, 0x02, 0x11, 0x02, 60, 0x11, 0x04, 10, 0x01, 0x04, 0x11, 0x04, 10, 0x00,
    ];
    let cfg = CompCfg {
        runs: Some(runs),
        ..CompCfg::default()
    };
    assert_eq!(
        comp_read_error(&cfg, 0, 16),
        ntfskit::Error::Corrupt("real cluster after a sparse one in a unit")
    );
}

#[test]
fn a_compressed_stream_that_is_not_whole_units_is_corrupt() {
    let runs = vec![
        0x11, 0x02, 60, 0x01, 0x02, 0x11, 0x04, 10, 0x01, 0x04, 0x11, 0x01, 10, 0x01, 0x02, 0x00,
    ];
    let cfg = CompCfg {
        runs: Some(runs),
        last_vcn: 14,
        allocated: 15 * 1024,
        real: 15 * 1024,
        initialized: 15 * 1024,
        ..CompCfg::default()
    };
    assert_eq!(
        comp_open_error(&cfg),
        ntfskit::Error::Corrupt("compressed stream is not whole units")
    );
}

#[test]
fn the_compression_unit_field_is_validated() {
    let with = |unit_field| CompCfg {
        unit_field,
        ..CompCfg::default()
    };
    assert_eq!(
        comp_open_error(&with(0)),
        ntfskit::Error::Unsupported("compression unit of 0")
    );
    // 2^11 clusters of 1,024 bytes is 2 MiB, past the 1 MiB cap; 2^64 overflows the shift.
    for n in [11u16, 40, 64, 0xFFFF] {
        assert_eq!(
            comp_open_error(&with(n)),
            ntfskit::Error::Limit("compression unit size"),
            "unit field {n}"
        );
    }
}

#[test]
fn the_unit_field_means_nothing_without_the_compressed_flag() {
    // Same attribute, flag clear: an ordinary stream whose runs are read as they are.
    let cfg = CompCfg {
        flags: 0,
        unit_field: 0,
        ..CompCfg::default()
    };
    let img = volimg::compressed_image(&cfg);
    let (vol, s) = comp_volume(&img);
    let c = common::CLUSTER;
    let mut b = vec![0u8; 1024];
    s.read_at(vol.source(), 0, &mut b).unwrap();
    assert_eq!(b, img[60 * c..61 * c]);
}

#[test]
fn compressed_streams_have_no_byte_extents() {
    let img = volimg::compressed_image(&CompCfg::default());
    let (_vol, s) = comp_volume(&img);
    assert!(matches!(
        s.extents(0, 16),
        Err(ntfskit::Error::Unsupported(_))
    ));
}

/// Patch an 8-byte field of record 2's `$DATA` attribute (derived image; offsets from the
/// non-resident header in `docs/sources.md`) and return the volume's error for reading it.
fn open_stream_error(field: usize, value: u64) -> ntfskit::Error {
    open_stream_error_with(&[(field, value)])
}

fn open_stream_error_with(patches: &[(usize, u64)]) -> ntfskit::Error {
    let mut img = common::image();
    for &(field, value) in patches {
        let at = common::MFT_LCN * common::CLUSTER + 2 * 1024 + 0x38 + field;
        img[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    let vol = Volume::open(&img[..]).unwrap();
    let rec = vol.read_record(2).unwrap();
    vol.stream(&rec, AttrType::Data, "").unwrap_err()
}

#[test]
fn runs_that_do_not_match_the_allocation_are_corrupt() {
    // last VCN 4 claims five clusters; the runs cover four. Allocated stays 4,096.
    assert!(matches!(
        open_stream_error(24, 4),
        ntfskit::Error::Corrupt(_)
    ));
}

#[test]
fn a_stream_larger_than_its_runs_is_corrupt() {
    // Real size 100,000 against four clusters (4,096 bytes).
    assert!(matches!(
        open_stream_error(48, 100_000),
        ntfskit::Error::Corrupt(_) | ntfskit::Error::Invalid(_)
    ));
}

#[test]
fn a_continuation_extent_is_unsupported() {
    assert_eq!(
        open_stream_error(16, 1),
        ntfskit::Error::Unsupported("continuation extent")
    );
}

#[test]
fn runs_shorter_than_the_declared_vcn_range_are_corrupt() {
    // Last VCN 4 (five clusters) with allocated 5,120, so the attribute's own size checks pass and
    // only the run total (four clusters) disagrees.
    assert_eq!(
        open_stream_error_with(&[(24, 4), (40, 5120)]),
        ntfskit::Error::Corrupt("data runs do not sum to the allocation")
    );
}

#[test]
fn sizes_beyond_the_runs_are_corrupt() {
    // Allocated, real and initialized all 100,000 against four clusters of runs and last VCN 3.
    assert_eq!(
        open_stream_error_with(&[(40, 100_000), (48, 100_000), (56, 100_000)]),
        ntfskit::Error::Corrupt("stream larger than its runs")
    );
}
