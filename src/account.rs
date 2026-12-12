use std::{error, fmt};

use rust_decimal::Decimal;

/// A client's single asset account.
///
/// Only `available` and `held` are stored. `total` is always calculated from
/// them, so `total = available + held` can't be broken. Fields are private so
/// balances only change through methods that keep them consistent.
///
/// Every change is all-or-nothing: if any part fails (locked account,
/// insufficient funds, a balance beyond [`MAX_BALANCE`]), the account is left
/// exactly as it was.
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

/// The largest balance an account may hold, and the most it may owe: 10²⁰.
///
/// `Decimal` holds 28–29 significant digits, so it keeps 4 decimal places
/// exactly only up to about 7.9 × 10²⁴. Beyond that, `checked_add` doesn't
/// fail: it quietly drops a decimal place and rounds. Capping available, held
/// and total far below that keeps every balance exact to 4 places, and 10²⁰
/// is still far beyond any real balance.
pub const MAX_BALANCE: Decimal = Decimal::from_parts(0x6310_0000, 0x6BC7_5E2D, 0x5, false, 0);

/// Why an account rejected a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountError {
    /// The account was frozen by a chargeback and accepts nothing further.
    Locked,
    /// A withdrawal of more than the available funds.
    InsufficientFunds,
    /// Available, held or total would go beyond ±[`MAX_BALANCE`].
    Overflow,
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
        // Can't overflow or round: `set_balances` keeps it within
        // `MAX_BALANCE`.
        self.available + self.held
    }

    /// Set by a chargeback. A locked account rejects all further changes.
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Credits `amount`: available and total increase.
    ///
    /// # Errors
    ///
    /// [`AccountError::Locked`] or [`AccountError::Overflow`].
    pub fn deposit(&mut self, amount: Decimal) -> Result<(), AccountError> {
        self.ensure_unlocked()?;
        self.set_balances(self.available.checked_add(amount), Some(self.held))
    }

    /// Debits `amount`: available and total decrease.
    ///
    /// # Errors
    ///
    /// [`AccountError::InsufficientFunds`] if `amount` is more than
    /// available, or [`AccountError::Locked`].
    pub fn withdraw(&mut self, amount: Decimal) -> Result<(), AccountError> {
        self.ensure_unlocked()?;
        if amount > self.available {
            return Err(AccountError::InsufficientFunds);
        }
        self.set_balances(self.available.checked_sub(amount), Some(self.held))
    }

    /// Holds `amount` for a dispute: available decreases, held increases,
    /// total is unchanged. Available may go negative if the funds were
    /// already withdrawn.
    ///
    /// # Errors
    ///
    /// [`AccountError::Locked`] or [`AccountError::Overflow`].
    pub fn hold(&mut self, amount: Decimal) -> Result<(), AccountError> {
        self.ensure_unlocked()?;
        self.set_balances(
            self.available.checked_sub(amount),
            self.held.checked_add(amount),
        )
    }

    /// Releases a held `amount` when a dispute is resolved: held decreases,
    /// available increases, total is unchanged.
    ///
    /// # Errors
    ///
    /// [`AccountError::Locked`] or [`AccountError::Overflow`].
    pub fn release(&mut self, amount: Decimal) -> Result<(), AccountError> {
        self.ensure_unlocked()?;
        self.set_balances(
            self.available.checked_add(amount),
            self.held.checked_sub(amount),
        )
    }

    /// Reverses a held `amount` and freezes the account: held and total
    /// decrease, and the account is locked.
    ///
    /// # Errors
    ///
    /// [`AccountError::Locked`] or [`AccountError::Overflow`].
    pub fn chargeback(&mut self, amount: Decimal) -> Result<(), AccountError> {
        self.ensure_unlocked()?;
        self.set_balances(Some(self.available), self.held.checked_sub(amount))?;
        self.locked = true;
        Ok(())
    }

    fn ensure_unlocked(&self) -> Result<(), AccountError> {
        if self.locked {
            Err(AccountError::Locked)
        } else {
            Ok(())
        }
    }

    /// Commits new balances only if available, held and their total are all
    /// within ±[`MAX_BALANCE`], so every balance stays exact to 4 places and
    /// `total()` can't overflow. `None` means the arithmetic itself overflowed.
    fn set_balances(
        &mut self,
        available: Option<Decimal>,
        held: Option<Decimal>,
    ) -> Result<(), AccountError> {
        let (Some(available), Some(held)) = (available, held) else {
            return Err(AccountError::Overflow);
        };
        let total = available.checked_add(held).ok_or(AccountError::Overflow)?;
        if [available, held, total]
            .iter()
            .any(|b| b.abs() > MAX_BALANCE)
        {
            return Err(AccountError::Overflow);
        }
        self.available = available;
        self.held = held;
        Ok(())
    }

    /// Builds an account in any state, for tests that only care about how an
    /// account is read or written, not how it got there.
    #[cfg(test)]
    pub(crate) fn with_balances(available: Decimal, held: Decimal, locked: bool) -> Self {
        Self {
            available,
            held,
            locked,
        }
    }
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Locked => "account is locked",
            Self::InsufficientFunds => "insufficient available funds",
            Self::Overflow => "balance would exceed the 10^20 limit",
        })
    }
}

impl error::Error for AccountError {}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use rust_decimal_macros::dec;

    use super::{AccountError::*, *};

    fn account(available: Decimal, held: Decimal) -> Account {
        Account::with_balances(available, held, false)
    }

    fn locked() -> Account {
        Account::with_balances(dec!(5), dec!(1), true)
    }

    #[test]
    fn new_account_is_empty_and_unlocked() {
        let account = Account::default();
        assert_eq!(account.available(), Decimal::ZERO);
        assert_eq!(account.held(), Decimal::ZERO);
        assert_eq!(account.total(), Decimal::ZERO);
        assert!(!account.is_locked());
    }

    #[rstest]
    #[case::available_only(dec!(1.5), dec!(0), dec!(1.5))]
    #[case::held_only(dec!(0), dec!(2.25), dec!(2.25))]
    #[case::both(dec!(1.5), dec!(2.25), dec!(3.75))]
    #[case::negative_available(dec!(-10), dec!(10), dec!(0))]
    #[case::negative_total(dec!(-10), dec!(0), dec!(-10))]
    fn total_is_available_plus_held(
        #[case] available: Decimal,
        #[case] held: Decimal,
        #[case] total: Decimal,
    ) {
        assert_eq!(account(available, held).total(), total);
    }

    #[test]
    fn deposit_increases_available() {
        let mut a = account(dec!(1), dec!(2));
        a.deposit(dec!(1.5)).unwrap();
        assert_eq!(a, account(dec!(2.5), dec!(2)));
    }

    #[rstest]
    #[case::partial(dec!(10), dec!(4), dec!(6))]
    #[case::exactly_available(dec!(10), dec!(10), dec!(0))]
    fn withdraw_decreases_available(
        #[case] available: Decimal,
        #[case] amount: Decimal,
        #[case] remaining: Decimal,
    ) {
        let mut a = account(available, dec!(3));
        a.withdraw(amount).unwrap();
        assert_eq!(a, account(remaining, dec!(3)));
    }

    #[rstest]
    #[case::more_than_available(dec!(10), dec!(10.0001))]
    #[case::held_funds_dont_count(dec!(1), dec!(2))]
    #[case::negative_available(dec!(-5), dec!(1))]
    fn withdraw_rejects_insufficient_funds(#[case] available: Decimal, #[case] amount: Decimal) {
        let mut a = account(available, dec!(3));
        assert_eq!(a.withdraw(amount), Err(InsufficientFunds));
        assert_eq!(a, account(available, dec!(3)));
    }

    #[test]
    fn hold_moves_available_to_held() {
        let mut a = account(dec!(10), dec!(0));
        a.hold(dec!(4)).unwrap();
        assert_eq!(a, account(dec!(6), dec!(4)));
        assert_eq!(a.total(), dec!(10));
    }

    #[test]
    fn hold_can_make_available_negative() {
        let mut a = account(dec!(0), dec!(0));
        a.hold(dec!(10)).unwrap();
        assert_eq!(a, account(dec!(-10), dec!(10)));
    }

    #[test]
    fn release_moves_held_to_available() {
        let mut a = account(dec!(6), dec!(4));
        a.release(dec!(4)).unwrap();
        assert_eq!(a, account(dec!(10), dec!(0)));
    }

    #[test]
    fn chargeback_removes_held_and_locks() {
        let mut a = account(dec!(6), dec!(4));
        a.chargeback(dec!(4)).unwrap();
        assert_eq!(a, Account::with_balances(dec!(6), dec!(0), true));
        assert_eq!(a.total(), dec!(6));
    }

    #[test]
    fn chargeback_can_leave_total_negative() {
        let mut a = account(dec!(-10), dec!(10));
        a.chargeback(dec!(10)).unwrap();
        assert_eq!(a.total(), dec!(-10));
    }

    #[rstest]
    #[case::deposit(Account::deposit)]
    #[case::withdraw(Account::withdraw)]
    #[case::hold(Account::hold)]
    #[case::release(Account::release)]
    #[case::chargeback(Account::chargeback)]
    fn locked_account_rejects_everything(
        #[case] change: fn(&mut Account, Decimal) -> Result<(), AccountError>,
    ) {
        let mut a = locked();
        assert_eq!(change(&mut a, dec!(1)), Err(Locked));
        assert_eq!(a, locked());
    }

    #[test]
    fn max_balance_is_ten_to_the_twentieth() {
        assert_eq!(MAX_BALANCE, dec!(100_000_000_000_000_000_000));
    }

    #[test]
    fn balance_may_reach_max_exactly() {
        let mut a = account(MAX_BALANCE - dec!(0.0001), dec!(0));
        assert_eq!(a.deposit(dec!(0.0001)), Ok(()));
        assert_eq!(a.available(), MAX_BALANCE);
    }

    /// Past ~7.9 × 10²⁴, `Decimal` addition rounds instead of failing. Before
    /// the cap this deposit was accepted and the balance silently gained
    /// 0.0005, printed with 3 decimal places.
    #[test]
    fn deposit_beyond_exact_decimal_range_is_rejected_not_rounded() {
        let mut a = Account::default();
        let largest_with_4_places = dec!(7922816251426433759354395.0335);
        assert_eq!(a.deposit(largest_with_4_places), Err(Overflow));
        assert_eq!(a, Account::default());
    }

    #[rstest]
    #[case::available_above(account(MAX_BALANCE, dec!(0)), Account::deposit as Change)]
    #[case::total_above(account(dec!(0), MAX_BALANCE), Account::deposit as Change)]
    #[case::available_below(account(-MAX_BALANCE, dec!(0)), Account::hold as Change)]
    #[case::held_above(account(dec!(0), MAX_BALANCE), Account::hold as Change)]
    fn change_past_max_balance_is_rejected_unchanged(
        #[case] start: Account,
        #[case] change: Change,
    ) {
        let mut a = start.clone();
        assert_eq!(change(&mut a, dec!(0.0001)), Err(Overflow));
        assert_eq!(a, start);
    }

    type Change = fn(&mut Account, Decimal) -> Result<(), AccountError>;

    #[test]
    fn deposit_overflow_is_rejected_unchanged() {
        let mut a = account(Decimal::MAX, dec!(0));
        assert_eq!(a.deposit(dec!(1)), Err(Overflow));
        assert_eq!(a, account(Decimal::MAX, dec!(0)));
    }

    #[test]
    fn deposit_whose_total_would_overflow_is_rejected() {
        // available alone fits, but available + held wouldn't.
        let mut a = account(dec!(0), Decimal::MAX);
        assert_eq!(a.deposit(dec!(1)), Err(Overflow));
        assert_eq!(a, account(dec!(0), Decimal::MAX));
    }
}
