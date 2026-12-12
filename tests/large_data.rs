//! Large generated inputs checked against an independent reference model.
//!
//! The golden tests pin down individual rules on small hand-written files.
//! These run thousands of interleaved transactions per account, plus the
//! generator's worst-case scenarios (see [`Scenario`]), which is where bugs in
//! how the rules combine would show up. Every account's final balances are
//! compared with a second, deliberately simple implementation.
//!
//! The model shares no code with the crate: it parses rows with `split(',')`,
//! keeps amounts as integer ten-thousandths (`i128`) rather than `Decimal`, and
//! formats the output itself. Agreement between the two is strong evidence
//! both are right; a mismatch prints the first differing account.

#[path = "support/generator.rs"]
mod generator;

use std::collections::{BTreeMap, HashMap};

use generator::{Config, Scenario};
use rstest::rstest;

/// 100k rows, run with every `cargo test` (a few seconds in debug builds).
///
/// - `realistic`: activity spread over every possible client ID, like a real feed, so most accounts
///   see only a few transactions.
/// - `realistic_few_clients`: the same rows over 50 clients, so each account sees thousands of
///   interleaved deposits, withdrawals and disputes, and several are locked by chargebacks partway
///   through.
/// - `deposits`, `disputes`, `hostile`: the generator's worst cases for memory, lookups and
///   malformed or rule-breaking input.
#[rstest]
#[case::realistic(Config::rows(100_000))]
#[case::realistic_few_clients(Config { clients: 50, ..Config::rows(100_000) })]
#[case::deposits(Config::rows(100_000).scenario(Scenario::Deposits))]
#[case::disputes(Config::rows(100_000).scenario(Scenario::Disputes))]
#[case::hostile(Config::rows(100_000).scenario(Scenario::Hostile))]
#[case::hostile_few_clients(Config { clients: 50, ..Config::rows(100_000).scenario(Scenario::Hostile) })]
#[case::realistic_scrambled_ids(Config::rows(100_000).scrambled_ids())]
#[case::hostile_scrambled_ids(Config::rows(100_000).scenario(Scenario::Hostile).scrambled_ids())]
fn matches_reference_model(#[case] config: Config) {
    check(config);
}

/// Millions of rows. Slow in debug builds, so run explicitly, in release:
///
/// ```text
/// cargo test --release --test large_data -- --ignored
/// ```
#[rstest]
#[case::realistic(Config::rows(5_000_000))]
#[case::realistic_few_clients(Config { clients: 1_000, ..Config::rows(5_000_000) })]
#[case::deposits(Config::rows(5_000_000).scenario(Scenario::Deposits))]
#[case::disputes(Config::rows(5_000_000).scenario(Scenario::Disputes))]
#[case::hostile(Config { clients: 1_000, ..Config::rows(5_000_000).scenario(Scenario::Hostile) })]
#[ignore = "slow: millions of rows; run with --release -- --ignored"]
fn matches_reference_model_at_scale(#[case] config: Config) {
    check(config);
}

fn check(config: Config) {
    let input = generator::generate(config);
    let model = Model::run(&input);
    model.assert_exercised(config);

    let mut output = Vec::new();
    let summary = toy_payments::process(input.as_bytes(), &mut output).expect("process");
    let output = String::from_utf8(output).expect("utf8");

    assert_eq!(summary.invalid_rows, model.invalid, "invalid rows");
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
            parse_amount(amount).expect("amount")
        });
        assert_eq!(total, available + held, "total = available + held: {line}");
        assert!(held >= 0, "held is never negative: {line}");
        assert!(locked == "true" || locked == "false", "locked: {line}");
    }
}

/// The engine's balance limit (10²⁰), in ten-thousandths. Available, held
/// and total must each stay within ±`LIMIT`.
const LIMIT: Amount = 10_i128.pow(24);

/// Amounts in ten-thousandths, so arithmetic is exact. `i128` so the hostile
/// scenario's amounts of up to 10²⁵ can't overflow.
type Amount = i128;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Deposit,
    Withdrawal,
    Dispute,
    Resolve,
    Chargeback,
}

/// The spec's rules, written as plainly as possible, independently of the
/// crate (see the module docs).
#[derive(Default)]
struct Model {
    accounts: BTreeMap<u16, ModelAccount>,
    deposits: HashMap<u32, ModelDeposit>,
    /// Rows that aren't valid transactions; should equal the engine's count.
    invalid: u64,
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
    /// Accepted rows by kind, in [`Kind`] order.
    applied: [u64; 5],
    locked: u64,
    insufficient_funds: u64,
    duplicate_deposit: u64,
    unknown_deposit: u64,
    wrong_client: u64,
    invalid_transition: u64,
    /// Disputes of funds already withdrawn, leaving `available` negative.
    negative_available: u64,
    /// Changes rejected for taking a balance past ±`LIMIT`.
    over_limit: u64,
}

impl Model {
    fn run(input: &str) -> Self {
        let mut model = Self::default();
        for line in input.lines().skip(1) {
            let Some((kind, client, tx, amount)) = parse_row(line) else {
                model.invalid += 1;
                continue;
            };
            if model.apply(kind, client, tx, amount) {
                model.stats.applied[kind as usize] += 1;
            } else {
                model.rejected += 1;
            }
        }
        model
    }

    /// Applies one valid row. Returns whether it was accepted.
    fn apply(&mut self, kind: Kind, client: u16, tx: u32, amount: Amount) -> bool {
        // Every valid row creates its client's account, even if rejected.
        let account = self.accounts.entry(client).or_default();
        if account.locked {
            self.stats.locked += 1;
            return false;
        }

        let (available, held) = (account.available, account.held);
        // The new (available, held) if the rules allow the change.
        let (new_available, new_held) = match kind {
            Kind::Deposit => {
                if self.deposits.contains_key(&tx) {
                    self.stats.duplicate_deposit += 1;
                    return false;
                }
                (available + amount, held)
            }
            Kind::Withdrawal => {
                if available < amount {
                    self.stats.insufficient_funds += 1;
                    return false;
                }
                (available - amount, held)
            }
            Kind::Dispute | Kind::Resolve | Kind::Chargeback => {
                let Some(deposit) = self.deposits.get(&tx) else {
                    self.stats.unknown_deposit += 1;
                    return false;
                };
                if deposit.client != client {
                    self.stats.wrong_client += 1;
                    return false;
                }
                let amount = deposit.amount;
                match (kind, deposit.state) {
                    (Kind::Dispute, DepositState::Processed) => (available - amount, held + amount),
                    (Kind::Resolve, DepositState::Disputed) => (available + amount, held - amount),
                    (Kind::Chargeback, DepositState::Disputed) => (available, held - amount),
                    _ => {
                        self.stats.invalid_transition += 1;
                        return false;
                    }
                }
            }
        };

        let total = new_available + new_held;
        if [new_available, new_held, total]
            .iter()
            .any(|b| b.abs() > LIMIT)
        {
            self.stats.over_limit += 1;
            return false;
        }

        // Allowed: commit the balances, then the deposit's new state.
        account.available = new_available;
        account.held = new_held;
        match kind {
            Kind::Deposit => {
                self.deposits.insert(
                    tx,
                    ModelDeposit {
                        client,
                        amount,
                        state: DepositState::Processed,
                    },
                );
            }
            Kind::Withdrawal => {}
            Kind::Dispute | Kind::Resolve | Kind::Chargeback => {
                let next = match kind {
                    Kind::Dispute => DepositState::Disputed,
                    Kind::Resolve => DepositState::Resolved,
                    _ => DepositState::ChargedBack,
                };
                if next == DepositState::ChargedBack {
                    account.locked = true;
                }
                if next == DepositState::Disputed && new_available < 0 {
                    self.stats.negative_available += 1;
                }
                if let Some(deposit) = self.deposits.get_mut(&tx) {
                    deposit.state = next;
                }
            }
        }
        true
    }

    /// Fails if the data was too tame to test what its scenario is for, e.g.
    /// if no chargeback happened or nothing was ever rejected.
    fn assert_exercised(&self, config: Config) {
        let s = &self.stats;
        let all_kinds = s.applied.iter().all(|&n| n > 0);
        let exercised = match config.scenario {
            Scenario::Realistic => {
                all_kinds && s.insufficient_funds > 0 && s.locked > 0 && s.negative_available > 0
            }
            Scenario::Deposits => {
                s.applied[Kind::Deposit as usize] == config.rows as u64
                    && self.accounts.len() == config.rows.min(usize::from(config.clients))
            }
            Scenario::Disputes => {
                self.rejected == 0
                    && s.applied[Kind::Dispute as usize] > 0
                    && s.applied[Kind::Resolve as usize] > 0
            }
            Scenario::Hostile => {
                all_kinds
                    && self.invalid > 0
                    && s.locked > 0
                    && s.insufficient_funds > 0
                    && s.duplicate_deposit > 0
                    && s.unknown_deposit > 0
                    && s.wrong_client > 0
                    && s.invalid_transition > 0
                    && s.negative_available > 0
                    && s.over_limit > 0
            }
        };
        assert!(
            exercised,
            "{:?} data skipped a path: {s:?}, invalid {}, rejected {}",
            config.scenario, self.invalid, self.rejected
        );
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

/// The spec's row rules: a known type (any letter case), a `u16` client, a
/// `u32` tx, a positive amount for deposits and withdrawals, and an empty or
/// missing amount for the rest. Fields are trimmed, and more than 4 is invalid.
/// Returns `None` for an invalid row. Dispute-type rows get amount 0.
fn parse_row(line: &str) -> Option<(Kind, u16, u32, Amount)> {
    let fields: Vec<&str> = line.split(',').map(str::trim).collect();
    if fields.len() > 4 {
        return None;
    }
    let (kind, client, tx) = (fields.first()?, fields.get(1)?, fields.get(2)?);
    let amount = fields.get(3).copied().unwrap_or("");

    let kind = match kind.to_ascii_lowercase().as_str() {
        "deposit" => Kind::Deposit,
        "withdrawal" => Kind::Withdrawal,
        "dispute" => Kind::Dispute,
        "resolve" => Kind::Resolve,
        "chargeback" => Kind::Chargeback,
        _ => return None,
    };
    let client = client.parse().ok()?;
    let tx = tx.parse().ok()?;
    let amount = match kind {
        Kind::Deposit | Kind::Withdrawal => parse_amount(amount).filter(|&a| a > 0)?,
        _ if amount.is_empty() => 0,
        _ => return None,
    };
    Some((kind, client, tx, amount))
}

/// `"-12.3456"` → `-123_456`. Accepts an optional `-`, digits, and up to 4
/// decimal places, which covers everything the generator and the output use.
fn parse_amount(s: &str) -> Option<Amount> {
    let (negative, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(fraction) || fraction.len() > 4 {
        return None;
    }
    let value = whole.parse::<Amount>().ok()? * 10_000
        + format!("{fraction:0<4}").parse::<Amount>().ok()?;
    Some(if negative { -value } else { value })
}

/// `-123_456` → `"-12.3456"`.
fn format_amount(value: Amount) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let abs = value.unsigned_abs();
    format!("{sign}{}.{:04}", abs / 10_000, abs % 10_000)
}
