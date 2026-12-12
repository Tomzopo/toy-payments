use std::{error, fmt};

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer};

/// Number of decimal places amounts are stored and output with.
pub const AMOUNT_PRECISION: u32 = 4;

/// A single transaction, read from a `type, client, tx, amount` row.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "TransactionRecord")]
pub struct Transaction {
    pub client: u16,
    pub tx: u32,
    pub kind: TransactionKind,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionError {
    /// A deposit or withdrawal without an amount.
    MissingAmount,
    /// A dispute, resolve or chargeback with an amount. These reference
    /// another transaction by `tx` instead.
    UnexpectedAmount,
}

impl fmt::Display for TransactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAmount => f.write_str("deposits and withdrawals need an amount"),
            Self::UnexpectedAmount => {
                f.write_str("disputes, resolves and chargebacks don't take an amount")
            }
        }
    }
}

impl error::Error for TransactionError {}

/// A CSV row as written, before checking which types carry an amount.
#[derive(Deserialize)]
struct TransactionRecord {
    #[serde(rename = "type")]
    kind: TransactionType,
    client: u16,
    tx: u32,
    /// Empty or missing for dispute, resolve and chargeback.
    /// Rounded to [`AMOUNT_PRECISION`] decimal places.
    #[serde(default, deserialize_with = "deserialize_amount")]
    amount: Option<Decimal>,
}

fn deserialize_amount<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
    Ok(Option::<Decimal>::deserialize(d)?.map(|a| a.round_dp(AMOUNT_PRECISION)))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum TransactionType {
    Deposit,
    Withdrawal,
    Dispute,
    Resolve,
    Chargeback,
}

impl TryFrom<TransactionRecord> for Transaction {
    type Error = TransactionError;

    fn try_from(record: TransactionRecord) -> Result<Self, Self::Error> {
        use TransactionType::*;

        let kind = match (record.kind, record.amount) {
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
            tx: record.tx,
            kind,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: TransactionType, amount: Option<&str>) -> TransactionRecord {
        TransactionRecord {
            kind,
            client: 1,
            tx: 2,
            amount: amount.map(|a| a.parse().expect("valid decimal")),
        }
    }

    fn convert(
        kind: TransactionType,
        amount: Option<&str>,
    ) -> Result<TransactionKind, TransactionError> {
        Transaction::try_from(record(kind, amount)).map(|t| {
            assert_eq!((t.client, t.tx), (1, 2));
            t.kind
        })
    }

    #[test]
    fn deposit_and_withdrawal_carry_their_amount() {
        let amount = Decimal::new(15, 1);
        assert_eq!(
            convert(TransactionType::Deposit, Some("1.5")),
            Ok(TransactionKind::Deposit { amount })
        );
        assert_eq!(
            convert(TransactionType::Withdrawal, Some("1.5")),
            Ok(TransactionKind::Withdrawal { amount })
        );
    }

    #[test]
    fn deposit_and_withdrawal_need_an_amount() {
        for kind in [TransactionType::Deposit, TransactionType::Withdrawal] {
            assert_eq!(convert(kind, None), Err(TransactionError::MissingAmount));
        }
    }

    #[test]
    fn dispute_resolve_and_chargeback_have_no_amount() {
        assert_eq!(
            convert(TransactionType::Dispute, None),
            Ok(TransactionKind::Dispute)
        );
        assert_eq!(
            convert(TransactionType::Resolve, None),
            Ok(TransactionKind::Resolve)
        );
        assert_eq!(
            convert(TransactionType::Chargeback, None),
            Ok(TransactionKind::Chargeback)
        );
    }

    #[test]
    fn dispute_resolve_and_chargeback_reject_an_amount() {
        for kind in [
            TransactionType::Dispute,
            TransactionType::Resolve,
            TransactionType::Chargeback,
        ] {
            assert_eq!(
                convert(kind, Some("1.0")),
                Err(TransactionError::UnexpectedAmount)
            );
        }
    }
}
