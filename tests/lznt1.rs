//! LZNT1 decompressor tests (row `ntfs.read.compressed`, algorithm part).
//!
//! Provenance of vectors:
//! - FROM [MS-XCA] 3.3: `SPEC_COMPRESSED` (59 bytes) and the 142-byte string it expands to. The
//!   expected text is taken from the section; its length (142) is asserted.
//! - HAND-BUILT from the rules of [MS-XCA] 2.5.1.x / 2.5.3, using the `Body` builder below, which
//!   only lays out flag bytes and little-endian words; every compressed word whose width depends
//!   on `U` is written out by hand as a literal hex value with the arithmetic in a comment.
//! - HOSTILE: deterministic mutations of the spec vector and an LCG byte stream.

#![allow(clippy::cast_possible_truncation)]

use ntfskit::Error;
use ntfskit::lznt1::{CHUNK_SIZE, decompress, decompress_unit};

/// [MS-XCA] 3.3, the 59-byte compressed output.
const SPEC_COMPRESSED: [u8; 59] = [
    0x38, 0xb0, 0x88, 0x46, 0x23, 0x20, 0x00, 0x20, 0x47, 0x20, 0x41, 0x00, 0x10, 0xa2, 0x47, 0x01,
    0xa0, 0x45, 0x20, 0x44, 0x00, 0x08, 0x45, 0x01, 0x50, 0x79, 0x00, 0xc0, 0x45, 0x20, 0x05, 0x24,
    0x13, 0x88, 0x05, 0xb4, 0x02, 0x4a, 0x44, 0xef, 0x03, 0x58, 0x02, 0x8c, 0x09, 0x16, 0x01, 0x48,
    0x45, 0x00, 0xbe, 0x00, 0x9e, 0x00, 0x04, 0x01, 0x18, 0x90, 0x00,
];

/// [MS-XCA] 3.3, the 142-byte ANSI string including the terminal NUL.
fn spec_plain() -> Vec<u8> {
    let text = "F# F# G A A G F# E D D E F# F# E E F# F# G A A G F# E D D E F# E D D E E F# D E F# G \
                F# D E F# G F# E D E A F# F# G A A G F# E D D E F# E D D";
    let mut v = text.as_bytes().to_vec();
    v.push(0);
    v
}

enum El {
    Lit(u8),
    Word(u16),
}

/// Lays out flag groups from a list of elements (no compression logic).
fn body(els: &[El]) -> Vec<u8> {
    let mut out = Vec::new();
    for group in els.chunks(8) {
        let mut flags = 0u8;
        let mut data = Vec::new();
        for (bit, e) in group.iter().enumerate() {
            match e {
                El::Lit(b) => data.push(*b),
                El::Word(w) => {
                    flags |= 1 << bit;
                    data.extend_from_slice(&w.to_le_bytes());
                }
            }
        }
        out.push(flags);
        out.extend(data);
    }
    out
}

fn chunk(compressed: bool, body: &[u8]) -> Vec<u8> {
    let size = u16::try_from(body.len() - 1).unwrap();
    assert!(size <= 0xFFF);
    let header = (if compressed { 0x8000 } else { 0 }) | 0x3000 | size;
    let mut v = header.to_le_bytes().to_vec();
    v.extend_from_slice(body);
    v
}

fn lits(bytes: &[u8]) -> Vec<El> {
    bytes.iter().map(|b| El::Lit(*b)).collect()
}

// ---- [MS-XCA] vector -------------------------------------------------------------------------

#[test]
fn spec_example_decompresses() {
    let plain = spec_plain();
    assert_eq!(plain.len(), 142);
    assert_eq!(decompress(&SPEC_COMPRESSED, 4096).unwrap(), plain);
}

#[test]
fn spec_example_header_is_0xb038() {
    // [MS-XCA] 3.3: header 0xB038, bit 15 set, signature 3, size field 56, chunk 59 bytes.
    assert_eq!(
        u16::from_le_bytes([SPEC_COMPRESSED[0], SPEC_COMPRESSED[1]]),
        0xB038
    );
    assert_eq!(SPEC_COMPRESSED.len(), 56 + 3);
}

#[test]
fn spec_example_with_end_marker_and_trailing_bytes() {
    // End_of_buffer is optional but allowed ([MS-XCA] 2.5.1.2); what follows it is ignored.
    let mut v = SPEC_COMPRESSED.to_vec();
    v.extend_from_slice(&[0, 0, 0xde, 0xad]);
    assert_eq!(decompress(&v, 4096).unwrap(), spec_plain());
}

#[test]
fn output_limit_is_exact() {
    assert_eq!(decompress(&SPEC_COMPRESSED, 142).unwrap().len(), 142);
    assert_eq!(
        decompress(&SPEC_COMPRESSED, 141),
        Err(Error::Limit("lznt1 output"))
    );
    assert_eq!(
        decompress(&SPEC_COMPRESSED, 0),
        Err(Error::Limit("lznt1 output"))
    );
}

// ---- hand-built: chunk structure ---------------------------------------------------------------

#[test]
fn empty_and_terminator_only_inputs_are_empty() {
    assert_eq!(decompress(&[], 10).unwrap(), Vec::<u8>::new());
    assert_eq!(decompress(&[0, 0], 10).unwrap(), Vec::<u8>::new());
}

#[test]
fn uncompressed_chunk_body_is_size_plus_one() {
    // [MS-XCA] 2.5.1.2: uncompressed data length is the size field plus 1.
    let v = chunk(false, b"hello");
    assert_eq!(v[..2], [0x04, 0x30]);
    assert_eq!(decompress(&v, 100).unwrap(), b"hello");
}

#[test]
fn two_chunks_concatenate_and_match_window_restarts_per_chunk() {
    let mut v = chunk(false, b"abc");
    v.extend(chunk(true, &body(&lits(b"xyz"))));
    assert_eq!(decompress(&v, 100).unwrap(), b"abcxyz");
}

#[test]
fn flag_bits_past_chunk_end_are_ignored() {
    // Flag byte 0xFF but bit 0 is a literal, bits 1..7 are set but no bytes follow: remaining bits are ignored ([MS-XCA] 2.5.3).
    let v = chunk(true, &[0xFE, b'q']);
    assert_eq!(decompress(&v, 10).unwrap(), b"q");
}

#[test]
fn compressed_chunk_with_flag_byte_only_is_empty() {
    assert_eq!(
        decompress(&chunk(true, &[0]), 10).unwrap(),
        Vec::<u8>::new()
    );
}

#[test]
fn overlapping_match_copies_forward() {
    // 'a' then word disp=1 len=10: stored disp 0, stored len 7, U=1 -> M=4: 0<<12 | 7.
    let v = chunk(true, &body(&[El::Lit(b'a'), El::Word(0x0007)]));
    assert_eq!(decompress(&v, 100).unwrap(), vec![b'a'; 11]);
}

// ---- hand-built: the displacement/length split depends on U ([MS-XCA] 2.5.1.4) ----------------

fn alphabet(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| b'a' + u8::try_from(i % 26).unwrap())
        .collect()
}

fn run_with_prefix(prefix_len: usize, word: u16) -> Vec<u8> {
    let p = alphabet(prefix_len);
    let mut els = lits(&p);
    els.push(El::Word(word));
    decompress(&chunk(true, &body(&els)), 8192).unwrap()
}

#[test]
fn m_is_4_when_u_is_16() {
    // U=16: 2^4 < 16 is false, so M=4. Word 0xF000: stored disp 15 -> 16, stored len 0 -> 3.
    let out = run_with_prefix(16, 0xF000);
    assert_eq!(out.len(), 19);
    assert_eq!(out[16..], out[0..3]);
}

#[test]
fn m_is_5_when_u_is_17() {
    // U=17: 2^4 < 17, so M=5 (5 disp bits, 11 length bits). Word 0x8000: stored disp 16 -> 17,
    // stored len 0 -> 3. (Read as M=4 the same word would mean displacement 9.)
    let out = run_with_prefix(17, 0x8000);
    assert_eq!(out.len(), 20);
    assert_eq!(out[17..], out[0..3]);
}

#[test]
fn m_is_11_at_u_2048_and_12_at_u_2049() {
    // U=2048: 2^10 < 2048 but 2^11 < 2048 is false, M=11: 11 disp bits, 5 length bits.
    // Word (2047 << 5) | 1: disp 2048, len 4.
    let out = run_with_prefix(2048, (2047 << 5) | 1);
    assert_eq!(out.len(), 2052);
    assert_eq!(out[2048..], out[0..4]);
    // U=2049: M=12: 12 disp bits, 4 length bits. Word (2048 << 4) | 15: disp 2049, len 18.
    let out = run_with_prefix(2049, (2048 << 4) | 15);
    assert_eq!(out.len(), 2049 + 18);
    assert_eq!(out[2049..], out[0..18]);
}

#[test]
fn m_stays_12_deep_in_a_chunk() {
    // U=2500: M=12. disp 2500 -> stored 2499 << 4, len 3.
    let out = run_with_prefix(2500, 2499 << 4);
    assert_eq!(out[2500..], out[0..3]);
}

// ---- errors --------------------------------------------------------------------------------------

#[test]
fn cut_off_header_is_truncated() {
    assert_eq!(decompress(&[0x38], 100), Err(Error::Truncated));
    let mut v = chunk(false, b"abc");
    v.push(0x38);
    assert_eq!(decompress(&v, 100), Err(Error::Truncated));
}

#[test]
fn chunk_running_past_input_is_truncated() {
    let v = chunk(false, b"abcdef");
    assert_eq!(decompress(&v[..v.len() - 1], 100), Err(Error::Truncated));
    assert_eq!(
        decompress(&SPEC_COMPRESSED[..58], 4096),
        Err(Error::Truncated)
    );
}

#[test]
fn bad_signature_is_corrupt() {
    // Signature 2 instead of 3.
    let mut v = chunk(false, b"abc");
    v[1] = 0x20 | (v[1] & 0x8F);
    assert!(matches!(decompress(&v, 100), Err(Error::Corrupt(_))));
    // Signature 0 with non-zero size.
    let mut v = chunk(false, b"abc");
    v[1] &= 0x8F;
    assert!(matches!(decompress(&v, 100), Err(Error::Corrupt(_))));
}

#[test]
fn back_reference_before_chunk_start_is_corrupt() {
    // A word first, with U=0.
    let v = chunk(true, &body(&[El::Word(0x0000)]));
    assert!(matches!(decompress(&v, 100), Err(Error::Corrupt(_))));
    // disp 3 with U=2.
    let v = chunk(true, &body(&[El::Lit(1), El::Lit(2), El::Word(0x2000)]));
    assert!(matches!(decompress(&v, 100), Err(Error::Corrupt(_))));
    // disp == U is fine: disp 2 (stored 1), U=2.
    let v = chunk(true, &body(&[El::Lit(1), El::Lit(2), El::Word(0x1000)]));
    assert_eq!(decompress(&v, 100).unwrap(), [1, 2, 1, 2, 1]);
}

#[test]
fn back_reference_does_not_reach_into_the_previous_chunk() {
    let mut v = chunk(false, b"abcdefgh");
    v.extend(chunk(true, &body(&[El::Lit(b'x'), El::Word(0x1000)])));
    // second chunk: U=1, disp 2 -> before its start.
    assert!(matches!(decompress(&v, 100), Err(Error::Corrupt(_))));
}

#[test]
fn compressed_word_cut_by_chunk_end_is_corrupt() {
    // Flag says word, only one byte left in the chunk.
    let v = chunk(true, &[0x01, 0x00]);
    assert!(matches!(decompress(&v, 100), Err(Error::Corrupt(_))));
}

#[test]
fn chunk_expanding_past_4096_is_corrupt() {
    // 'a' then len 3+4095 (= 4098 bytes) at U=1, M=4: stored len 4095 = 0x0FFF.
    let v = chunk(true, &body(&[El::Lit(b'a'), El::Word(0x0FFF)]));
    assert!(matches!(decompress(&v, 1 << 20), Err(Error::Corrupt(_))));
    // Exactly 4096: 'a' + len 4095 (stored 4092 = 0x0FFC).
    let v = chunk(true, &body(&[El::Lit(b'a'), El::Word(0x0FFC)]));
    assert_eq!(decompress(&v, 1 << 20).unwrap(), vec![b'a'; CHUNK_SIZE]);
}

#[test]
fn full_size_uncompressed_chunk_is_accepted() {
    let data = alphabet(CHUNK_SIZE);
    assert_eq!(decompress(&chunk(false, &data), CHUNK_SIZE).unwrap(), data);
}

#[test]
fn limit_applies_to_uncompressed_and_literal_growth() {
    assert_eq!(
        decompress(&chunk(false, b"abcdef"), 5),
        Err(Error::Limit("lznt1 output"))
    );
    let v = chunk(true, &body(&lits(b"abcdef")));
    assert_eq!(decompress(&v, 5), Err(Error::Limit("lznt1 output")));
    assert_eq!(decompress(&v, 6).unwrap(), b"abcdef");
    // Match growth.
    let v = chunk(true, &body(&[El::Lit(b'a'), El::Word(0x0007)]));
    assert_eq!(decompress(&v, 10), Err(Error::Limit("lznt1 output")));
}

#[test]
fn limit_is_global_across_chunks() {
    let mut v = chunk(false, b"abc");
    v.extend(chunk(false, b"def"));
    assert_eq!(decompress(&v, 5), Err(Error::Limit("lznt1 output")));
    assert_eq!(decompress(&v, 6).unwrap(), b"abcdef");
}

// ---- unit policy -------------------------------------------------------------------------------

#[test]
fn unit_is_zero_padded_to_unit_size() {
    let out = decompress_unit(&SPEC_COMPRESSED, 4096).unwrap();
    assert_eq!(out.len(), 4096);
    assert_eq!(out[..142], spec_plain()[..]);
    assert!(out[142..].iter().all(|b| *b == 0));
}

#[test]
fn unit_exact_and_oversize() {
    assert_eq!(
        decompress_unit(&SPEC_COMPRESSED, 142).unwrap(),
        spec_plain()
    );
    assert_eq!(
        decompress_unit(&SPEC_COMPRESSED, 141),
        Err(Error::Limit("lznt1 output"))
    );
}

#[test]
fn empty_unit_is_all_zero() {
    assert_eq!(decompress_unit(&[0, 0], 16).unwrap(), vec![0u8; 16]);
}

#[test]
fn unit_errors_propagate() {
    assert_eq!(
        decompress_unit(&SPEC_COMPRESSED[..30], 4096),
        Err(Error::Truncated)
    );
}

// ---- hostile ---------------------------------------------------------------------------------

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
}

fn check(input: &[u8]) {
    for max in [0usize, 1, 17, 142, 4096, 5000, 20000] {
        if let Ok(out) = decompress(input, max) {
            assert!(out.len() <= max, "output {} over limit {max}", out.len());
        }
        if let Ok(out) = decompress_unit(input, max.min(8192)) {
            assert_eq!(out.len(), max.min(8192));
        }
    }
}

#[test]
fn every_truncation_of_the_spec_vector_is_handled() {
    for n in 0..SPEC_COMPRESSED.len() {
        check(&SPEC_COMPRESSED[..n]);
    }
    // A truncated compressed chunk can never succeed with the full output.
    for n in 1..SPEC_COMPRESSED.len() {
        assert_ne!(decompress(&SPEC_COMPRESSED[..n], 4096), Ok(spec_plain()));
    }
}

#[test]
fn every_single_bit_flip_of_the_spec_vector_is_handled() {
    for byte in 0..SPEC_COMPRESSED.len() {
        for bit in 0..8 {
            let mut v = SPEC_COMPRESSED;
            v[byte] ^= 1 << bit;
            check(&v);
        }
    }
}

#[test]
fn random_bytes_and_random_headers_are_handled() {
    let mut rng = Lcg(0x1234_5678_9abc_def0);
    for _ in 0..3000 {
        let len = (rng.next() % 300) as usize;
        let mut v: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        if v.len() >= 2 && rng.next() % 4 != 0 {
            // Make the header plausible: signature 3, bit 15 random, size within the input.
            let size = (rng.next() as usize) % (v.len() - 1);
            let h = 0x3000u16 | ((rng.next() as u16 & 1) << 15) | size as u16;
            v[..2].copy_from_slice(&h.to_le_bytes());
        }
        check(&v);
    }
}

#[test]
fn huge_declared_sizes_do_not_allocate_or_panic() {
    // Header claims 4096 bytes of body; input has 3. Limit enormous: must be Truncated.
    assert_eq!(
        decompress(&[0xFF, 0xBF, 1, 2, 3], usize::MAX),
        Err(Error::Truncated)
    );
    assert_eq!(decompress_unit(&[0xFF, 0xBF, 1], 64), Err(Error::Truncated));
}
