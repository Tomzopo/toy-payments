use rust_decimal::Decimal;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransactionType {
    /// Example: `deposit, 1, 1, 1.0`
    Deposit,
    /// Example: `withdrawal, 2, 2, 1.0`
    Withdrawal,
    /// Example: `dispute, 1, 1`
    Dispute,
    /// Example: `resolve, 1, 1`
    Resolve,
    /// Example: `chargeback, 1, 1`
    Chargeback,
}

/// A single transaction: `type, client, tx, amount`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Transaction {
    #[serde(rename = "type")]
    pub kind: TransactionType,
    pub client: u16,
    pub tx: u32,
    /// Empty or missing for dispute, resolve and chargeback.
    pub amount: Option<Decimal>,
}
