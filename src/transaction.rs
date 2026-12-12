//! A transaction as the engine sees it, and the row rules that turn a CSV
//! row into one: which types need an amount, and that amounts are positive.

use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Deserializer, de};

use crate::ids::{ClientId, TransactionId};

/// Number of decimal places amounts are stored and output with.
pub const AMOUNT_PRECISION: u32 = 4;

/// How amounts are rounded to [`AMOUNT_PRECISION`]. Half-to-even (banker's)
/// rounding avoids the upward bias half-up rounding accumulates across many
/// transactions.
pub const AMOUNT_ROUNDING: RoundingStrategy = RoundingStrategy::MidpointNearestEven;

/// A single transaction, read from a `type, client, tx, amount` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transaction {
    pub client: ClientId,
    /// The `tx` column.
    pub id: TransactionId,
    pub kind: TransactionKind,
}

/// What a transaction does. Deposits and withdrawals carry an amount; the
/// others refer to an earlier deposit by the transaction's `id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionKind {
    /// Credits the client: available and total increase by `amount`.
    ///
    /// Example: `deposit, 1, 1, 1.0`
    Deposit { amount: Decimal },
    /// Debits the client: available and total decrease by `amount`.
    ///
    /// Fails, leaving the account unchanged, if available funds are less
    /// than `amount`.
    ///
    /// Example: `withdrawal, 2, 2, 1.0`
    Withdrawal { amount: Decimal },
    /// Claims the transaction `tx` was erroneous. Its amount is held:
    /// available decreases, held increases, total is unchanged.
    ///
    /// Ignored if `tx` doesn't exist.
    ///
    /// Example: `dispute, 1, 1`
    Dispute,
    /// Ends the dispute on `tx` and releases its amount: held decreases,
    /// available increases, total is unchanged.
    ///
    /// Ignored if `tx` doesn't exist or isn't under dispute.
    ///
    /// Example: `resolve, 1, 1`
    Resolve,
    /// Ends the dispute on `tx` by reversing it: held and total decrease by
    /// its amount, and the account is frozen.
    ///
    /// Ignored if `tx` doesn't exist or isn't under dispute.
    ///
    /// Example: `chargeback, 1, 1`
    Chargeback,
}

impl TransactionKind {
    /// The `type` column's name, e.g. `deposit`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Deposit { .. } => "deposit",
            Self::Withdrawal { .. } => "withdrawal",
            Self::Dispute => "dispute",
            Self::Resolve => "resolve",
            Self::Chargeback => "chargeback",
        }
    }

    /// The amount, for deposits and withdrawals.
    pub fn amount(&self) -> Option<Decimal> {
        match self {
            Self::Deposit { amount } | Self::Withdrawal { amount } => Some(*amount),
            Self::Dispute | Self::Resolve | Self::Chargeback => None,
        }
    }
}

/// Why a well-formed row isn't a valid transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TransactionError {
    /// A deposit or withdrawal without an amount.
    #[error("deposits and withdrawals need an amount")]
    MissingAmount,
    /// A dispute, resolve or chargeback with an amount. These reference
    /// another transaction by `tx` instead.
    #[error("disputes, resolves and chargebacks don't take an amount")]
    UnexpectedAmount,
    /// A deposit or withdrawal whose amount is zero or negative after
    /// rounding to [`AMOUNT_PRECISION`] decimal places. The type gives the
    /// direction, so amounts are always positive. Account balances can still
    /// go negative, e.g. a chargeback on funds already withdrawn.
    #[error("deposits and withdrawals need a positive amount")]
    NonPositiveAmount,
}

/// A CSV row as written, before checking which types carry an amount.
/// Converted to a [`Transaction`] with `TryFrom`.
#[derive(Deserialize)]
pub(crate) struct TransactionRecord {
    #[serde(rename = "type")]
    kind: TransactionType,
    client: ClientId,
    tx: TransactionId,
    /// Empty or missing for dispute, resolve and chargeback.
    /// Rounded to [`AMOUNT_PRECISION`] decimal places.
    #[serde(default, deserialize_with = "deserialize_amount")]
    amount: Option<Decimal>,
}

/// Parses the amount from its string form so it never passes through `f64`
/// (the default `Decimal` impl lets `csv` infer a float), then rounds it.
fn deserialize_amount<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
    let amount: Option<Decimal> = rust_decimal::serde::str_option::deserialize(d)?;
    Ok(amount.map(|a| a.round_dp_with_strategy(AMOUNT_PRECISION, AMOUNT_ROUNDING)))
}

/// The `type` column. Matched case-insensitively, so `deposit`, `Deposit`
/// and `DEPOSIT` are all accepted.
#[derive(Clone, Copy)]
enum TransactionType {
    Deposit,
    Withdrawal,
    Dispute,
    Resolve,
    Chargeback,
}

impl TransactionType {
    /// Every type, in the order of [`Self::NAMES`].
    const ALL: [Self; 5] = [
        Self::Deposit,
        Self::Withdrawal,
        Self::Dispute,
        Self::Resolve,
        Self::Chargeback,
    ];
    const NAMES: &[&str] = &["deposit", "withdrawal", "dispute", "resolve", "chargeback"];
}

impl<'de> Deserialize<'de> for TransactionType {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // Borrowed from the CSV record, so no allocation per row.
        let name = <&str>::deserialize(d)?;
        Self::ALL
            .into_iter()
            .zip(Self::NAMES)
            .find(|(_, known)| known.eq_ignore_ascii_case(name))
            .map(|(kind, _)| kind)
            .ok_or_else(|| de::Error::unknown_variant(name, Self::NAMES))
    }
}

impl TryFrom<TransactionRecord> for Transaction {
    type Error = TransactionError;

    fn try_from(record: TransactionRecord) -> Result<Self, Self::Error> {
        use TransactionType::*;

        let kind = match (record.kind, record.amount) {
            (Deposit | Withdrawal, Some(amount)) if amount <= Decimal::ZERO => {
                return Err(TransactionError::NonPositiveAmount);
            }
            (Deposit, Some(amount)) => TransactionKind::Deposit { amount },
            (Withdrawal, Some(amount)) => TransactionKind::Withdrawal { amount },
            (Deposit | Withdrawal, None) => return Err(TransactionError::MissingAmount),
            (Dispute, None) => TransactionKind::Dispute,
            (Resolve, None) => TransactionKind::Resolve,
            (Chargeback, None) => TransactionKind::Chargeback,
            (Dispute | Resolve | Chargeback, Some(_)) => {
                return Err(TransactionError::UnexpectedAmount);
            }
        };

        Ok(Self {
            client: record.client,
            id: record.tx,
            kind,
        })
    }
}

#[cfg(test)]
mod tests {
    use TransactionError::*;
    use TransactionKind::{Chargeback, Dispute, Resolve};
    use rstest::rstest;
    use rust_decimal_macros::dec;

    use super::*;
    use crate::input_parser::ParseError;

    /// Parses a single CSV row under a `type, client, tx, amount` header.
    fn parse(row: &str) -> Result<Transaction, ParseError> {
        let data = format!("type, client, tx, amount\n{row}\n");
        crate::input_parser::read_transactions(data.as_bytes())
            .next()
            .expect("one row")
    }

    fn deposit(amount: Decimal) -> TransactionKind {
        TransactionKind::Deposit { amount }
    }

    fn withdrawal(amount: Decimal) -> TransactionKind {
        TransactionKind::Withdrawal { amount }
    }

    #[rstest]
    #[case::deposit("deposit, 1, 2, 1.5", deposit(dec!(1.5)))]
    #[case::withdrawal("withdrawal, 1, 2, 1.5", withdrawal(dec!(1.5)))]
    #[case::dispute("dispute, 1, 2,", Dispute)]
    #[case::dispute_without_amount_column("dispute, 1, 2", Dispute)]
    #[case::resolve("resolve, 1, 2,", Resolve)]
    #[case::chargeback("chargeback, 1, 2,", Chargeback)]
    // Amounts are parsed exactly, never via f64.
    #[case::full_precision(
        "deposit, 1, 2, 12345678901234567.0001",
        deposit(dec!(12345678901234567.0001))
    )]
    #[case::scientific_notation("deposit, 1, 2, 1e2", deposit(dec!(100)))]
    // Amounts are rounded to 4 decimal places, half to even.
    #[case::half_rounds_down_to_even("deposit, 1, 2, 1.00005", deposit(dec!(1.0000)))]
    #[case::half_rounds_up_to_even("deposit, 1, 2, 1.00015", deposit(dec!(1.0002)))]
    #[case::above_half_rounds_up("withdrawal, 1, 2, 1.00016", withdrawal(dec!(1.0002)))]
    fn parses_valid_rows(#[case] row: &str, #[case] kind: TransactionKind) {
        let expected = Transaction {
            client: ClientId(1),
            id: TransactionId(2),
            kind,
        };
        assert_eq!(parse(row).expect("valid row"), expected);
    }

    #[rstest]
    #[case::deposit("deposit, 1, 2, 1.5", Some(dec!(1.5)))]
    #[case::withdrawal("withdrawal, 1, 2, 1.5", Some(dec!(1.5)))]
    #[case::dispute("dispute, 1, 2,", None)]
    #[case::resolve("resolve, 1, 2,", None)]
    #[case::chargeback("chargeback, 1, 2,", None)]
    fn name_and_amount_match_the_row(#[case] row: &str, #[case] amount: Option<Decimal>) {
        let kind = parse(row).expect("valid row").kind;
        assert!(row.starts_with(kind.name()), "{row} named {}", kind.name());
        assert_eq!(kind.amount(), amount);
    }

    #[rstest]
    #[case::deposit_without_amount("deposit, 1, 2,", MissingAmount)]
    #[case::withdrawal_without_amount_column("withdrawal, 1, 2", MissingAmount)]
    #[case::dispute_with_amount("dispute, 1, 2, 1.0", UnexpectedAmount)]
    #[case::resolve_with_amount("resolve, 1, 2, 1.0", UnexpectedAmount)]
    #[case::chargeback_with_amount("chargeback, 1, 2, 1.0", UnexpectedAmount)]
    #[case::zero("withdrawal, 1, 2, 0", NonPositiveAmount)]
    #[case::rounds_to_zero("deposit, 1, 2, 0.00004", NonPositiveAmount)]
    #[case::negative("deposit, 1, 2, -1.5", NonPositiveAmount)]
    #[case::smallest_negative("withdrawal, 1, 2, -0.0001", NonPositiveAmount)]
    fn rejects_invalid_rows(#[case] row: &str, #[case] expected: TransactionError) {
        match parse(row) {
            Err(ParseError::Invalid { err, .. }) => assert_eq!(err, expected),
            other => panic!("expected {expected:?}, got {other:?}"),
        }
    }
}
