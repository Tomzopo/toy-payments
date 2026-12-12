use rust_decimal::Decimal;

/// A client's single asset account.
///
/// Only `available` and `held` are stored. `total` is always calculated from
/// them, so `total = available + held` can't be broken. Fields are private so
/// balances only change through methods that keep them consistent.
///
/// Balances are signed. Disputing a deposit whose funds were already withdrawn
/// pushes `available` below zero, and a chargeback can then leave `total`
/// negative: the client owes money.
///
/// The client ID isn't stored here. It's the key accounts are looked up by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Account {
    available: Decimal,
    held: Decimal,
    locked: bool,
}

impl Account {
    /// Funds that can be withdrawn or traded.
    pub fn available(&self) -> Decimal {
        self.available
    }

    /// Funds held while a dispute is open.
    pub fn held(&self) -> Decimal {
        self.held
    }

    /// All funds, available or held.
    pub fn total(&self) -> Decimal {
        self.available + self.held
    }

    /// Set by a chargeback. A locked account rejects all further transactions.
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Builds an account in any state, for tests that only care about how an
    /// account is read or written, not how it got there.
    #[cfg(test)]
    pub(crate) fn with_balances(available: &str, held: &str, locked: bool) -> Self {
        Self {
            available: available.parse().expect("valid decimal"),
            held: held.parse().expect("valid decimal"),
            locked,
        }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[test]
    fn new_account_is_empty_and_unlocked() {
        let account = Account::default();
        assert_eq!(account.available(), Decimal::ZERO);
        assert_eq!(account.held(), Decimal::ZERO);
        assert_eq!(account.total(), Decimal::ZERO);
        assert!(!account.is_locked());
    }

    #[rstest]
    #[case::available_only("1.5", "0", "1.5")]
    #[case::held_only("0", "2.25", "2.25")]
    #[case::both("1.5", "2.25", "3.75")]
    #[case::negative_available("-10", "10", "0")]
    #[case::negative_total("-10", "0", "-10")]
    fn total_is_available_plus_held(
        #[case] available: &str,
        #[case] held: &str,
        #[case] total: &str,
    ) {
        let account = Account::with_balances(available, held, false);
        assert_eq!(account.total(), total.parse::<Decimal>().unwrap());
    }
}
