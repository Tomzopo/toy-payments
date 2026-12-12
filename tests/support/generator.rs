//! Deterministic transaction CSV generator for benchmarks and large-data
//! tests.
//!
//! Uses a built-in SplitMix64 generator rather than a `rand` dependency, so the
//! same seed gives byte-identical output on every machine and across
//! dependency updates.

// Shared via `#[path]` by targets that each use only part of it.
#![allow(dead_code)]

use std::io::{self, Write};

/// Shape of the generated data.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub rows: usize,
    pub clients: u16,
    pub seed: u64,
}

impl Config {
    /// `rows` rows over every possible client, with a fixed seed.
    pub fn rows(rows: usize) -> Self {
        Self {
            rows,
            clients: u16::MAX,
            seed: 0x5EED,
        }
    }
}

/// Generates a CSV with a header and `config.rows` rows, in roughly the mix a
/// real feed might have (per 10,000 rows):
///
/// | rows  | kind                                           |
/// |-------|------------------------------------------------|
/// | 6,000 | deposit                                        |
/// | 2,800 | withdrawal                                     |
/// |   700 | dispute of an earlier deposit                  |
/// |   499 | resolve of a disputed deposit                  |
/// |     1 | chargeback of a disputed deposit (locks it)    |
///
/// Chargebacks are kept rare on purpose: each one locks its account for good,
/// and a locked account rejects everything after, so common chargebacks would
/// soon lock every account and leave the engine only rejecting rows. At 10M
/// rows over 65,535 clients, about 1.5% of accounts end up locked.
///
/// Rejections still happen naturally (withdrawals beyond the balance, rows for
/// locked accounts), so the engine's error paths are exercised too.
pub fn generate(config: Config) -> String {
    let mut out = Vec::with_capacity(config.rows * 32 + 32);
    // Writing to a Vec can't fail, and every row is ASCII.
    let _ = write_csv(config, &mut out);
    String::from_utf8(out).unwrap_or_default()
}

/// Like [`generate`], but streams rows to `out`, so files far larger than
/// memory can be written. Wrap files in a `BufWriter`.
///
/// # Errors
///
/// Returns any error from writing to `out`.
pub fn write_csv(config: Config, mut out: impl Write) -> io::Result<()> {
    let mut rng = SplitMix64(config.seed);
    out.write_all(b"type, client, tx, amount\n")?;

    // (tx, client) of deposits, so disputes can reference real ones.
    let mut deposits: Vec<(u32, u16)> = Vec::new();
    // Deposits currently being disputed, to resolve or charge back.
    let mut disputed: Vec<(u32, u16)> = Vec::new();

    for i in 0..config.rows {
        let tx = u32::try_from(i + 1).unwrap_or(u32::MAX);
        let client = 1 + (rng.next() % u64::from(config.clients)) as u16;
        let roll = rng.next() % 10_000;

        match roll {
            0..6_000 => {
                deposits.push((tx, client));
                writeln!(out, "deposit, {client}, {tx}, {}", amount(&mut rng))
            }
            6_000..8_800 => writeln!(out, "withdrawal, {client}, {tx}, {}", amount(&mut rng)),
            8_800..9_500 if !deposits.is_empty() => {
                let (tx, client) = deposits.swap_remove(rng.below(deposits.len()));
                disputed.push((tx, client));
                writeln!(out, "dispute, {client}, {tx},")
            }
            9_500..9_999 if !disputed.is_empty() => {
                let (tx, client) = disputed.swap_remove(rng.below(disputed.len()));
                writeln!(out, "resolve, {client}, {tx},")
            }
            9_999 if !disputed.is_empty() => {
                let (tx, client) = disputed.swap_remove(rng.below(disputed.len()));
                writeln!(out, "chargeback, {client}, {tx},")
            }
            // A dispute-type roll with nothing to dispute yet: deposit instead.
            _ => {
                deposits.push((tx, client));
                writeln!(out, "deposit, {client}, {tx}, {}", amount(&mut rng))
            }
        }?;
    }
    Ok(())
}

/// An amount from 0.0001 to 1,000.0000, with up to 4 decimal places.
fn amount(rng: &mut SplitMix64) -> String {
    let ten_thousandths = 1 + rng.next() % 10_000_000;
    format!(
        "{}.{:04}",
        ten_thousandths / 10_000,
        ten_thousandths % 10_000
    )
}

/// SplitMix64: tiny, fast, and statistically fine for test data.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform-enough index below `len` (`len` > 0).
    fn below(&mut self, len: usize) -> usize {
        (self.next() % len as u64) as usize
    }
}
