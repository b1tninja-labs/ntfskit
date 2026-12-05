//! The allocation probe for ROADMAP row `ntfs.hostile.alloc`: the table of crafted inputs in
//! `tests/crafted/mod.rs` (volumes, records, attributes, run lists, LZNT1 streams and index nodes
//! with counts and lengths at their extremes) run under a counting global allocator, asserting a
//! bound on the largest single allocation and on the peak live bytes of each case, and that each
//! case ends the way the table says.
//!
//! Every input is **derived**: built by the library's test builder (`tests/common`, from
//! `docs/sources.md`) and then damaged; none is a capture.
//!
//! One `#[test]` only. The allocator is process-wide, so a second test running in parallel would
//! pollute the counters; the cases run one after another and each run resets them. The inputs are
//! all built before the first reset, so only what the crate allocates is measured.
//!
//! The caps are per case, in the table. The default is [`SMALL`](../../tests/crafted/mod.rs): a
//! record or two and a small read buffer. The two larger ones follow from a crate cap that is
//! itself the thing under test: 65,536 decoded runs of 32 bytes each (`MAX_RUNS`, 2 MiB), and an
//! LZNT1 output limit of 100,000 bytes. A case whose field would, unchecked, ask for tens of MiB
//! (a 32 MiB MFT record, 200,000 runs, a 2^40-byte unit) sits far above its cap.

#![allow(
    clippy::unreadable_literal,
    clippy::too_many_lines,
    clippy::wildcard_imports,
    clippy::cast_possible_truncation,
    dead_code
)]

#[path = "../../tests/common/mod.rs"]
mod common;
#[path = "../../tests/crafted/mod.rs"]
mod crafted;

use std::hint::black_box;

use crafted::{Expect, kind};
use ntfskit_allocprobe::counting_alloc::{Counting, Stats};

#[global_allocator]
static ALLOC: Counting = Counting::new();

const MIB: u64 = 1 << 20;

/// What a run did: the measured sizes and a one-word result.
struct Row {
    case: String,
    stats: Stats,
    result: String,
    single_cap: u64,
    peak_cap: u64,
}

/// Reset, run `f`, and return its stats. The closure's result is dropped inside the measured
/// region so frees are counted too.
fn measure<T>(f: impl FnOnce() -> T) -> (Stats, T) {
    ALLOC.reset();
    let out = f();
    let stats = ALLOC.stats();
    (stats, out)
}

#[test]
fn crafted_inputs_never_allocate_from_an_unchecked_field() {
    // A control for the probe itself: it sees a 3 MiB allocation and does not see a 1 KiB one.
    let (s, ()) = measure(|| {
        let v = black_box(vec![7u8; 3 << 20]);
        black_box(&v);
    });
    assert!(s.max_single >= 3 * MIB && s.max_single < 4 * MIB, "{s:?}");
    assert!(s.peak_live >= 3 * MIB, "{s:?}");
    let (s, ()) = measure(|| {
        let v = black_box(vec![7u8; 1024]);
        black_box(&v);
    });
    assert!(s.max_single >= 1024 && s.max_single < 4096, "{s:?}");

    let cases = crafted::cases();
    assert!(cases.len() >= 80, "{} cases", cases.len());
    let mut rows: Vec<Row> = Vec::new();
    let mut failures: Vec<String> = Vec::new();

    for case in &cases {
        let (stats, got) = measure(|| black_box(crafted::run(black_box(&case.input))));
        let ended_as_expected = match (case.expect, &got) {
            (Expect::Ok, Ok(())) => true,
            (Expect::Err(k), Err(e)) => kind(e) == k,
            _ => false,
        };
        if !ended_as_expected {
            failures.push(format!(
                "{}: expected {:?}, got {got:?}",
                case.name, case.expect
            ));
        }
        if stats.max_single > case.single_cap || stats.peak_live > case.peak_cap {
            failures.push(format!(
                "{}: max single {} (cap {}), peak {} (cap {})",
                case.name, stats.max_single, case.single_cap, stats.peak_live, case.peak_cap
            ));
        }
        rows.push(Row {
            case: case.name.clone(),
            stats,
            result: if got.is_ok() { "ok" } else { "err" }.to_string(),
            single_cap: case.single_cap,
            peak_cap: case.peak_cap,
        });
    }

    println!(
        "{:<84} {:>10} {:>10} {:>10} {:>10} {:>6} result",
        "case", "max single", "cap", "peak live", "cap", "calls"
    );
    for r in &rows {
        println!(
            "{:<84} {:>10} {:>10} {:>10} {:>10} {:>6} {}",
            r.case,
            r.stats.max_single,
            r.single_cap,
            r.stats.peak_live,
            r.peak_cap,
            r.stats.calls,
            r.result
        );
    }
    let worst = rows.iter().fold((0, 0), |(a, b), r| {
        (a.max(r.stats.max_single), b.max(r.stats.peak_live))
    });
    println!(
        "worst: max single {} bytes, peak {} bytes",
        worst.0, worst.1
    );

    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // The controls must still open and read: the probe does not fail a valid input, and it saw
    // the crate allocate (a probe that counted nothing would pass everything).
    let controls: Vec<&Row> = rows.iter().filter(|r| r.case.contains("control")).collect();
    assert!(controls.len() >= 3);
    assert!(controls.iter().all(|r| r.result == "ok"));
    assert!(controls.iter().any(|r| r.stats.calls > 0));
}
