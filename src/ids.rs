//! Distinct types for client and transaction IDs, so one can't be passed
//! where the other is expected. Both (de)serialize as their bare integer.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Identifies a client, and so their single asset account.
///
/// `Ord` because accounts are kept in a `BTreeMap` for sorted output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(transparent)]
pub struct ClientId(pub u16);

/// Identifies a transaction. Globally unique across all clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(transparent)]
pub struct TransactionId(pub u32);

impl fmt::Display for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Display for TransactionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
