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
    pub scenario: Scenario,
    /// Transaction IDs in pseudo-random order instead of ascending. The spec
    /// only promises IDs are unique, and ascending IDs flatter ordered maps.
    pub scrambled_ids: bool,
}

impl Config {
    /// `rows` realistic rows over every possible client, with a fixed seed.
    pub fn rows(rows: usize) -> Self {
        Self {
            rows,
            clients: u16::MAX,
            seed: 0x5EED,
            scenario: Scenario::Realistic,
            scrambled_ids: false,
        }
    }

    pub fn scenario(self, scenario: Scenario) -> Self {
        Self { scenario, ..self }
    }

    pub fn scrambled_ids(self) -> Self {
        Self {
            scrambled_ids: true,
            ..self
        }
    }

    /// The transaction ID of the `n`th generated transaction (from 1).
    /// Scrambling multiplies by an odd constant, wrapping at 2³², which maps
    /// every `u32` to a different one, so IDs stay unique.
    fn tx_id(&self, n: usize) -> u32 {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        if self.scrambled_ids {
            n.wrapping_mul(0x9E37_79B1)
        } else {
            n
        }
    }
}

/// What kind of feed to generate. Everything but `Realistic` is a worst case
/// for one aspect of the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    /// A plausible mix of transactions (see [`write_csv`]).
    Realistic,
    /// Worst case for memory: every row is a deposit with a new transaction
    /// ID, cycling through every client. Every row is stored and none is ever
    /// freed, so memory grows with the whole input.
    Deposits,
    /// Worst case for lookups: the first half of the rows are deposits, the
    /// rest alternate disputes and resolves of deposits picked at random from
    /// all of them. Every row after the first half is a random access into a
    /// map of `rows / 2` deposits, which defeats the CPU cache.
    Disputes,
    /// Worst case for correctness: every kind of partner error and invalid
    /// row, mixed in with valid transactions, with mixed-case types, padded
    /// fields, missing trailing columns and amounts up to 10²⁵. See
    /// [`Generator::hostile`].
    Hostile,
}

impl Scenario {
    pub const ALL: [Self; 4] = [
        Self::Realistic,
        Self::Deposits,
        Self::Disputes,
        Self::Hostile,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Realistic => "realistic",
            Self::Deposits => "deposits",
            Self::Disputes => "disputes",
            Self::Hostile => "hostile",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// Generates a CSV with a header and `config.rows` rows.
pub fn generate(config: Config) -> String {
    let mut out = Vec::with_capacity(config.rows * 32 + 32);
    // Writing to a Vec can't fail, and every row is ASCII.
    let _ = write_csv(config, &mut out);
    String::from_utf8(out).unwrap_or_default()
}

/// Like [`generate`], but streams rows to `out`, so files far larger than
/// memory can be written. Wrap files in a `BufWriter`.
///
/// The `Realistic` mix, per 10,000 rows:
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
///
/// # Errors
///
/// Returns any error from writing to `out`.
pub fn write_csv(config: Config, mut out: impl Write) -> io::Result<()> {
    out.write_all(b"type, client, tx, amount\n")?;
    let mut generator = Generator {
        config,
        rng: SplitMix64(config.seed),
        deposits: Vec::new(),
        disputed: Vec::new(),
        resolved: Vec::new(),
        withdrawals: Vec::new(),
    };
    for i in 0..config.rows {
        let tx = config.tx_id(i + 1);
        match config.scenario {
            Scenario::Realistic => generator.realistic(&mut out, tx),
            Scenario::Deposits => generator.deposits(&mut out, i, tx),
            Scenario::Disputes => generator.disputes(&mut out, i, tx),
            Scenario::Hostile => generator.hostile(&mut out, i, tx),
        }?;
    }
    Ok(())
}

/// A `Hostile` row before formatting. Fields are strings so they can hold
/// invalid values, like a client ID that doesn't fit a `u16`.
struct Row {
    kind: String,
    client: String,
    tx: String,
    /// `None` leaves the amount column off entirely.
    amount: Option<String>,
}

impl Row {
    fn new(kind: &str, client: u16, tx: u32, amount: Option<String>) -> Self {
        Self {
            kind: kind.into(),
            client: client.to_string(),
            tx: tx.to_string(),
            amount,
        }
    }

    /// A dispute, resolve or chargeback, with an empty amount column or none
    /// at all (both valid).
    fn dispute(kind: &str, client: u16, tx: u32, rng: &mut SplitMix64) -> Self {
        let amount = (rng.next() % 2 == 0).then(String::new);
        Self::new(kind, client, tx, amount)
    }
}

/// Row-by-row state: the (tx, client) of earlier rows, so later ones can refer
/// to them.
struct Generator {
    config: Config,
    rng: SplitMix64,
    /// Deposits not (yet) disputed.
    deposits: Vec<(u32, u16)>,
    /// Deposits currently disputed, to resolve or charge back.
    disputed: Vec<(u32, u16)>,
    /// Resolved deposits (`Hostile` only), to try disputing again.
    resolved: Vec<(u32, u16)>,
    /// Withdrawals (`Hostile` only), to try disputing.
    withdrawals: Vec<(u32, u16)>,
}

impl Generator {
    fn random_client(&mut self) -> u16 {
        1 + (self.rng.next() % u64::from(self.config.clients)) as u16
    }

    fn realistic(&mut self, out: &mut impl Write, tx: u32) -> io::Result<()> {
        let client = self.random_client();
        let roll = self.rng.next() % 10_000;
        let rng = &mut self.rng;

        match roll {
            0..6_000 => {
                self.deposits.push((tx, client));
                writeln!(out, "deposit, {client}, {tx}, {}", amount(rng))
            }
            6_000..8_800 => writeln!(out, "withdrawal, {client}, {tx}, {}", amount(rng)),
            8_800..9_500 if !self.deposits.is_empty() => {
                let (tx, client) = take_random(&mut self.deposits, rng);
                self.disputed.push((tx, client));
                writeln!(out, "dispute, {client}, {tx},")
            }
            9_500..9_999 if !self.disputed.is_empty() => {
                let (tx, client) = take_random(&mut self.disputed, rng);
                writeln!(out, "resolve, {client}, {tx},")
            }
            9_999 if !self.disputed.is_empty() => {
                let (tx, client) = take_random(&mut self.disputed, rng);
                writeln!(out, "chargeback, {client}, {tx},")
            }
            // A dispute-type roll with nothing to dispute yet: deposit instead.
            _ => {
                self.deposits.push((tx, client));
                writeln!(out, "deposit, {client}, {tx}, {}", amount(rng))
            }
        }
    }

    fn deposits(&mut self, out: &mut impl Write, i: usize, tx: u32) -> io::Result<()> {
        let client = 1 + (i % usize::from(self.config.clients)) as u16;
        writeln!(out, "deposit, {client}, {tx}, {}", amount(&mut self.rng))
    }

    fn disputes(&mut self, out: &mut impl Write, i: usize, tx: u32) -> io::Result<()> {
        if i < self.config.rows / 2 || (self.deposits.is_empty() && self.disputed.is_empty()) {
            let client = self.random_client();
            self.deposits.push((tx, client));
            return writeln!(out, "deposit, {client}, {tx}, {}", amount(&mut self.rng));
        }

        let rng = &mut self.rng;
        let dispute =
            !self.deposits.is_empty() && (self.disputed.is_empty() || rng.next() % 2 == 0);
        if dispute {
            let (tx, client) = take_random(&mut self.deposits, rng);
            self.disputed.push((tx, client));
            writeln!(out, "dispute, {client}, {tx},")
        } else {
            // A resolved deposit can't be disputed again, so it leaves the
            // pools for good.
            let (tx, client) = take_random(&mut self.disputed, rng);
            writeln!(out, "resolve, {client}, {tx},")
        }
    }

    /// One row of the `Hostile` mix, per 10,000 rows:
    ///
    /// | rows  | kind                                                  |
    /// |-------|-------------------------------------------------------|
    /// | 3,000 | deposit                                               |
    /// | 1,500 | withdrawal (amounts up to 10²⁵, so often too much)    |
    /// |   800 | dispute of an earlier deposit                         |
    /// |   500 | resolve of a disputed deposit                         |
    /// |     1 | chargeback of a disputed deposit                      |
    /// |   499 | deposit reusing an earlier deposit's transaction ID   |
    /// |   500 | dispute, resolve or chargeback of an unknown tx       |
    /// |   500 | dispute, resolve or chargeback by the wrong client    |
    /// |   500 | resolve or chargeback of an undisputed deposit        |
    /// |   500 | dispute of a disputed or resolved deposit             |
    /// |   300 | dispute of a withdrawal                               |
    /// |   400 | invalid: unknown transaction type                     |
    /// |   400 | invalid: bad, missing or comma-split amount           |
    /// |   300 | invalid: client or tx ID out of range                 |
    /// |   300 | invalid: dispute, resolve or chargeback with amount   |
    ///
    /// Rows whose pool is still empty (nothing to dispute yet) become
    /// deposits. Every row also gets random letter case in its type and
    /// random spaces and tabs around its fields, and dispute-type rows
    /// randomly drop the trailing amount column. None of that makes a row
    /// invalid.
    fn hostile(&mut self, out: &mut impl Write, i: usize, tx: u32) -> io::Result<()> {
        let client = self.random_client();
        let roll = self.rng.next() % 10_000;
        let row = match roll {
            0..5_801 => self.hostile_valid(roll, client, tx),
            5_801..8_600 => self.hostile_partner_error(roll, client, i),
            _ => self.hostile_invalid(roll, client, tx),
        };
        // Deposits, and any roll whose pool is still empty.
        let row = row.unwrap_or_else(|| {
            self.deposits.push((tx, client));
            Row::new("deposit", client, tx, Some(big_amount(&mut self.rng)))
        });
        self.write_with_noise(out, row)
    }

    /// Valid transactions (rolls 0–5,800). `None` for a deposit.
    fn hostile_valid(&mut self, roll: u64, client: u16, tx: u32) -> Option<Row> {
        let rng = &mut self.rng;
        Some(match roll {
            1_500..3_000 => {
                self.withdrawals.push((tx, client));
                Row::new("withdrawal", client, tx, Some(big_amount(rng)))
            }
            4_500..5_300 if !self.deposits.is_empty() => {
                let (tx, client) = take_random(&mut self.deposits, rng);
                self.disputed.push((tx, client));
                Row::dispute("dispute", client, tx, rng)
            }
            5_300..5_800 if !self.disputed.is_empty() => {
                let (tx, client) = take_random(&mut self.disputed, rng);
                self.resolved.push((tx, client));
                Row::dispute("resolve", client, tx, rng)
            }
            5_800 if !self.disputed.is_empty() => {
                let (tx, client) = take_random(&mut self.disputed, rng);
                Row::dispute("chargeback", client, tx, rng)
            }
            _ => return None,
        })
    }

    /// Well-formed rows the engine must reject (rolls 5,801–8,599). `None`
    /// if there's nothing earlier to refer to yet.
    fn hostile_partner_error(&mut self, roll: u64, client: u16, i: usize) -> Option<Row> {
        let clients = self.config.clients;
        let rng = &mut self.rng;
        Some(match roll {
            // Duplicate: an earlier deposit's ID.
            5_801..6_300 if !self.deposits.is_empty() => {
                let (old_tx, _) = pick_random(&self.deposits, rng);
                Row::new("deposit", client, old_tx, Some(big_amount(rng)))
            }
            // Unknown: the ID a later row would get if there were twice as
            // many, so never a real deposit.
            6_300..6_800 => {
                let unknown = self.config.tx_id(self.config.rows + i + 1);
                Row::dispute(any_dispute_kind(rng), client, unknown, rng)
            }
            // Wrong client: someone else's deposit.
            6_800..7_300 if !self.deposits.is_empty() && clients > 1 => {
                let (tx, owner) = pick_random(&self.deposits, rng);
                let other = owner % clients + 1;
                Row::dispute(any_dispute_kind(rng), other, tx, rng)
            }
            // Invalid transition: resolve or charge back an undisputed deposit.
            7_300..7_800 if !self.deposits.is_empty() => {
                let (tx, client) = pick_random(&self.deposits, rng);
                let kind = ["resolve", "chargeback"][rng.below(2)];
                Row::dispute(kind, client, tx, rng)
            }
            // Invalid transition: dispute a disputed or resolved deposit.
            7_800..8_300 if !self.disputed.is_empty() || !self.resolved.is_empty() => {
                let use_resolved =
                    self.disputed.is_empty() || (!self.resolved.is_empty() && rng.next() % 2 == 0);
                let pool = if use_resolved {
                    &self.resolved
                } else {
                    &self.disputed
                };
                let (tx, client) = pick_random(pool, rng);
                Row::dispute("dispute", client, tx, rng)
            }
            // Not a deposit: dispute a withdrawal.
            8_300..8_600 if !self.withdrawals.is_empty() => {
                let (tx, client) = pick_random(&self.withdrawals, rng);
                Row::dispute("dispute", client, tx, rng)
            }
            _ => return None,
        })
    }

    /// Rows that aren't valid transactions at all (rolls 8,600–9,999). `None`
    /// if there's nothing earlier to refer to yet.
    fn hostile_invalid(&mut self, roll: u64, client: u16, tx: u32) -> Option<Row> {
        let rng = &mut self.rng;
        Some(match roll {
            8_600..9_000 => {
                let kind = ["transfer", "refund", "deposits", "", "withdraw"][rng.below(5)];
                Row::new(kind, client, tx, Some(amount(rng)))
            }
            9_000..9_400 => {
                let kind = ["deposit", "withdrawal"][rng.below(2)];
                let bad = [
                    "0", "0.0000", "-5.0", "", "abc", "1.2.3", "1,000.00", "1.0,",
                ][rng.below(8)];
                let amount = (rng.next() % 4 != 0).then(|| bad.to_string());
                Row::new(kind, client, tx, amount)
            }
            9_400..9_700 => {
                let mut row = Row::new("deposit", client, tx, None);
                if rng.next() % 2 == 0 {
                    row.client = "65536".into();
                } else {
                    row.tx = "4294967296".into();
                }
                row.amount = Some(amount(rng));
                row
            }
            9_700..10_000 if !self.deposits.is_empty() => {
                let (tx, client) = pick_random(&self.deposits, rng);
                Row::new(any_dispute_kind(rng), client, tx, Some(amount(rng)))
            }
            _ => return None,
        })
    }

    /// Writes `row` with random letter case in its type and random spaces and
    /// tabs around each field, none of which makes it invalid.
    fn write_with_noise(&mut self, out: &mut impl Write, row: Row) -> io::Result<()> {
        let rng = &mut self.rng;
        let kind = random_case(&row.kind, rng);
        let (client, tx) = (row.client, row.tx);
        let [a, b, c, d, e, f] = std::array::from_fn(|_| pad(rng));
        write!(out, "{a}{kind}{b},{c}{client}{d},{e}{tx}{f}")?;
        if let Some(amount) = row.amount {
            let [a, b] = std::array::from_fn(|_| pad(rng));
            write!(out, ",{a}{amount}{b}")?;
        }
        writeln!(out)
    }
}

fn any_dispute_kind(rng: &mut SplitMix64) -> &'static str {
    ["dispute", "resolve", "chargeback"][rng.below(3)]
}

fn take_random(pool: &mut Vec<(u32, u16)>, rng: &mut SplitMix64) -> (u32, u16) {
    pool.swap_remove(rng.below(pool.len()))
}

fn pick_random(pool: &[(u32, u16)], rng: &mut SplitMix64) -> (u32, u16) {
    pool[rng.below(pool.len())]
}

/// An amount from 0.0001 to 1,000.0000, with exactly 4 decimal places.
fn amount(rng: &mut SplitMix64) -> String {
    let ten_thousandths = 1 + rng.next() % 10_000_000;
    format!(
        "{}.{:04}",
        ten_thousandths / 10_000,
        ten_thousandths % 10_000
    )
}

/// A positive amount with 0 to 4 decimal places: usually under 1,000, about
/// one in ten up to 10¹², and one in a hundred huge (19 to 25 digits), past
/// the engine's 10²⁰ balance limit and `Decimal`'s exact range.
fn big_amount(rng: &mut SplitMix64) -> String {
    let whole: u128 = match rng.next() % 100 {
        0 => {
            let digits = 19 + rng.below(7) as u32;
            (u128::from(rng.next()) << 64 | u128::from(rng.next())) % 10_u128.pow(digits)
        }
        1..10 => u128::from(rng.next() % 1_000_000_000_000),
        _ => u128::from(rng.next() % 1_000),
    };
    let decimals = rng.below(5);
    let fraction = rng.next() % 10_u64.pow(decimals as u32);
    // Never zero: that's an invalid row, which this isn't meant to be.
    let whole = if whole == 0 && fraction == 0 {
        1
    } else {
        whole
    };
    match decimals {
        0 => whole.to_string(),
        d => format!("{whole}.{fraction:0d$}"),
    }
}

/// `deposit` → e.g. `dEPoSit`.
fn random_case(s: &str, rng: &mut SplitMix64) -> String {
    s.chars()
        .map(|c| {
            if rng.next() % 2 == 0 {
                c.to_ascii_uppercase()
            } else {
                c
            }
        })
        .collect()
}

/// Whitespace the reader must trim: usually none, sometimes spaces or a tab.
fn pad(rng: &mut SplitMix64) -> &'static str {
    ["", "", "", " ", "  ", "\t"][rng.below(6)]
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
