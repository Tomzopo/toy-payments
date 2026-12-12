//! Throughput benchmarks, using the built-in (nightly-only) bench harness:
//!
//! ```sh
//! cargo +nightly bench
//! ```
//!
//! Three stages, each over generated inputs of increasing size:
//! - `parse`: CSV bytes to `Transaction`s
//! - `engine`: applying already-parsed transactions
//! - `process`: the full pipeline, CSV in to accounts CSV out
//!
//! Inputs come from a seeded generator, so results are comparable between runs
//! and machines. Generating them isn't measured.

#![feature(test)]
#![allow(
    clippy::expect_used,
    reason = "benchmark setup failing should stop the run loudly"
)]

extern crate test;

use std::{hint::black_box, io};

use test::Bencher;
use toy_payments::{engine::Engine, input_parser::read_transactions, transaction::Transaction};

#[path = "../tests/support/generator.rs"]
mod generator;

fn csv(rows: usize) -> String {
    generator::generate(generator::Config::rows(rows))
}

fn parsed(rows: usize) -> Vec<Transaction> {
    read_transactions(csv(rows).as_bytes())
        .filter_map(Result::ok)
        .collect()
}

fn bench_parse(b: &mut Bencher, rows: usize) {
    let csv = csv(rows);
    // Reported as MB/s of CSV input.
    b.bytes = csv.len() as u64;
    b.iter(|| {
        read_transactions(black_box(csv.as_bytes()))
            .filter(Result::is_ok)
            .count()
    });
}

fn bench_engine(b: &mut Bencher, rows: usize) {
    let txs = parsed(rows);
    b.iter(|| {
        // The harness has no untimed per-iteration setup, so this clone is
        // measured too. It's a flat copy, small next to applying each row.
        let mut engine = Engine::default();
        for tx in black_box(txs.clone()) {
            // Rejections are part of the workload.
            let _ = engine.apply(tx);
        }
        engine
    });
}

fn bench_process(b: &mut Bencher, rows: usize) {
    let csv = csv(rows);
    b.bytes = csv.len() as u64;
    b.iter(|| toy_payments::process(black_box(csv.as_bytes()), io::sink()).expect("process"));
}

/// One `#[bench]` per stage and size, named e.g. `parse::rows_100k`.
macro_rules! sizes {
    ($stage:ident, $bench:ident) => {
        mod $stage {
            use super::*;

            #[bench]
            fn rows_1k(b: &mut Bencher) {
                $bench(b, 1_000);
            }

            #[bench]
            fn rows_100k(b: &mut Bencher) {
                $bench(b, 100_000);
            }

            #[bench]
            fn rows_1m(b: &mut Bencher) {
                $bench(b, 1_000_000);
            }
        }
    };
}

sizes!(parse, bench_parse);
sizes!(engine, bench_engine);
sizes!(process, bench_process);
