//! Large generated inputs checked against an independent reference model.
//!
//! The golden tests pin down individual rules on small hand-written files.
//! These run thousands of interleaved transactions per account, which is where
//! bugs in how the rules combine would show up, and compare every account's
//! final balances with a second, deliberately simple implementation.
//!
//! The model shares no code with the crate: it parses rows with `split(',')`,
//! keeps amounts as integer ten-thousandths (`i64`) rather than `Decimal`, and
//! formats the output itself. Agreement between the two is strong evidence
//! both are right; a mismatch prints the first differing account.

#[path = "support/generator.rs"]
mod generator;

use std::collections::{BTreeMap, HashMap};

use generator::Config;
use rstest::rstest;

/// 100k rows, run with every `cargo test` (about a second in debug builds).
///
/// - `many_clients`: activity spread over every possible client ID, like a real feed, so most
///   accounts see only a few transactions.
/// - `few_clients`: the same rows over 50 clients, so each account sees thousands of interleaved
///   deposits, withdrawals and disputes, and several are locked by chargebacks partway through.
#[rstest]
#[case::many_clients(Config::rows(100_000))]
#[case::few_clients(Config { clients: 50, ..Config::rows(100_000) })]
fn matches_reference_model(#[case] config: Config) {
    check(config);
}

/// Millions of rows. Slow in debug builds, so run explicitly, in release:
///
/// ```text
/// cargo test --release --test large_data -- --ignored
/// ```
#[rstest]
#[case::many_clients(Config::rows(5_000_000))]
#[case::few_clients(Config { clients: 1_000, ..Config::rows(5_000_000) })]
#[ignore = "slow: millions of rows; run with --release -- --ignored"]
fn matches_reference_model_at_scale(#[case] config: Config) {
    check(config);
}

fn check(config: Config) {
    let input = generator::generate(config);
    let model = Model::run(&input);
    model.assert_exercised();

    let mut output = Vec::new();
    let summary = toy_payments::process(input.as_bytes(), &mut output).expect("process");
    let output = String::from_utf8(output).expect("utf8");

    assert_eq!(summary.invalid_rows, 0, "generated rows are all valid");
    assert_eq!(
        summary.ignored_transactions, model.rejected,
        "rejected rows"
    );

    let expected = model.to_csv();
    if output != expected {
        let first_diff = output
            .lines()
            .zip(expected.lines())
            .find(|(got, want)| got != want);
        panic!(
            "output differs from the model ({} vs {} lines); first differing row: {first_diff:?}",
            output.lines().count(),
            expected.lines().count(),
        );
    }
    check_invariants(&output);
}

/// Properties of the output that hold whatever the input was.
fn check_invariants(output: &str) {
    let mut lines = output.lines();
    assert_eq!(lines.next(), Some("client,available,held,total,locked"));

    let mut previous_client = 0;
    for line in lines {
        let fields: Vec<&str> = line.split(',').collect();
        let [client, available, held, total, locked] = fields[..] else {
            panic!("expected 5 fields: {line}");
        };

        let client: u16 = client.parse().expect("client");
        assert!(client > previous_client, "sorted, unique clients: {line}");
        previous_client = client;

        let [available, held, total] = [available, held, total].map(|amount| {
            let decimals = amount.split_once('.').map(|(_, d)| d.len());
            assert_eq!(decimals, Some(4), "4 decimal places: {line}");
            parse_amount(amount)
        });
        assert_eq!(total, available + held, "total = available + held: {line}");
        assert!(held >= 0, "held is never negative: {line}");
        assert!(locked == "true" || locked == "false", "locked: {line}");
    }
}

/// Amounts in ten-thousandths, so arithmetic is exact.
type Amount = i64;

/// The spec's rules, written as plainly as possible, independently of the
/// crate (see the module docs).
#[derive(Default)]
struct Model {
    accounts: BTreeMap<u16, ModelAccount>,
    deposits: HashMap<u32, ModelDeposit>,
    /// Transactions the rules reject; should equal the engine's ignored count.
    rejected: u64,
    /// How often each interesting path was taken, so the test fails loudly if
    /// a generator change stops the data from exercising them.
    stats: Stats,
}

#[derive(Default)]
struct ModelAccount {
    available: Amount,
    held: Amount,
    locked: bool,
}

struct ModelDeposit {
    client: u16,
    amount: Amount,
    state: DepositState,
}

#[derive(Clone, Copy, PartialEq)]
enum DepositState {
    Processed,
    Disputed,
    Resolved,
    ChargedBack,
}

#[derive(Default, Debug)]
struct Stats {
    applied: [u64; 5],
    insufficient_funds: u64,
    locked_rejections: u64,
    /// Disputes of funds already withdrawn, leaving `available` negative.
    negative_available: u64,
}

impl Model {
    fn run(input: &str) -> Self {
        let mut model = Self::default();
        for line in input.lines().skip(1) {
            let fields: Vec<&str> = line.split(',').map(str::trim).collect();
            let [kind, client, tx, amount] = fields[..] else {
                panic!("generator wrote an unexpected row: {line}");
            };
            let client = client.parse().expect("client");
            let tx = tx.parse().expect("tx");
            if model.apply(kind, client, tx, amount) {
                model.stats.applied[kind_index(kind)] += 1;
            } else {
                model.rejected += 1;
            }
        }
        model
    }

    /// Applies one row. Returns whether it was accepted.
    fn apply(&mut self, kind: &str, client: u16, tx: u32, amount: &str) -> bool {
        // Every row creates its client's account, even if rejected.
        let account = self.accounts.entry(client).or_default();
        if account.locked {
            self.stats.locked_rejections += 1;
            return false;
        }

        match kind {
            "deposit" => {
                if self.deposits.contains_key(&tx) {
                    return false;
                }
                let amount = parse_amount(amount);
                account.available += amount;
                self.deposits.insert(
                    tx,
                    ModelDeposit {
                        client,
                        amount,
                        state: DepositState::Processed,
                    },
                );
                true
            }
            "withdrawal" => {
                let amount = parse_amount(amount);
                if account.available < amount {
                    self.stats.insufficient_funds += 1;
                    return false;
                }
                account.available -= amount;
                true
            }
            "dispute" | "resolve" | "chargeback" => {
                let Some(deposit) = self.deposits.get_mut(&tx) else {
                    return false;
                };
                if deposit.client != client {
                    return false;
                }
                let amount = deposit.amount;
                match (kind, deposit.state) {
                    ("dispute", DepositState::Processed) => {
                        account.available -= amount;
                        account.held += amount;
                        deposit.state = DepositState::Disputed;
                        if account.available < 0 {
                            self.stats.negative_available += 1;
                        }
                    }
                    ("resolve", DepositState::Disputed) => {
                        account.held -= amount;
                        account.available += amount;
                        deposit.state = DepositState::Resolved;
                    }
                    ("chargeback", DepositState::Disputed) => {
                        account.held -= amount;
                        account.locked = true;
                        deposit.state = DepositState::ChargedBack;
                    }
                    _ => return false,
                }
                true
            }
            _ => panic!("generator wrote an unknown type: {kind}"),
        }
    }

    /// Fails if the data was too tame to test much, e.g. if no chargeback
    /// happened or nothing was ever rejected.
    fn assert_exercised(&self) {
        let s = &self.stats;
        let exercised = s.applied.iter().all(|&n| n > 0)
            && s.insufficient_funds > 0
            && s.locked_rejections > 0
            && s.negative_available > 0;
        assert!(exercised, "generated data skipped a path: {s:?}");
    }

    fn to_csv(&self) -> String {
        let mut out = String::from("client,available,held,total,locked\n");
        for (client, a) in &self.accounts {
            out += &format!(
                "{client},{},{},{},{}\n",
                format_amount(a.available),
                format_amount(a.held),
                format_amount(a.available + a.held),
                a.locked,
            );
        }
        out
    }
}

fn kind_index(kind: &str) -> usize {
    match kind {
        "deposit" => 0,
        "withdrawal" => 1,
        "dispute" => 2,
        "resolve" => 3,
        _ => 4,
    }
}

/// `"-12.3456"` → `-123_456`. Expects 1 to 4 decimal places, as the generator
/// and the output both use.
fn parse_amount(s: &str) -> Amount {
    let (negative, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (whole, fraction) = s.split_once('.').expect("amount has a decimal point");
    let fraction = format!("{fraction:0<4}");
    let value: Amount = whole.parse::<Amount>().expect("whole part") * 10_000
        + fraction.parse::<Amount>().expect("fraction");
    if negative { -value } else { value }
}

/// `-123_456` → `"-12.3456"`.
fn format_amount(value: Amount) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let abs = value.unsigned_abs();
    format!("{sign}{}.{:04}", abs / 10_000, abs % 10_000)
}
