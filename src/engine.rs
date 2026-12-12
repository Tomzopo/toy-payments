//! Applies transactions to client accounts, one at a time.

use std::collections::{BTreeMap, btree_map::Entry};

use rust_decimal::Decimal;
use tracing::{debug, trace};

use crate::{
    account::{Account, AccountError},
    ids::{ClientId, TransactionId},
    transaction::{Transaction, TransactionKind},
    transaction_state::{DisputeEvent, InvalidTransition, TransactionState},
};

/// Holds every client's account and the deposits that may still be disputed.
///
/// One engine per input stream, with no shared state, so separate streams can
/// be processed concurrently with an engine each.
#[derive(Debug, Default)]
pub struct Engine {
    /// A `BTreeMap` so accounts iterate in client order, giving deterministic
    /// output. With at most 65,536 clients (`u16`), a lookup is ~16
    /// comparisons, no slower in practice than hashing. Memory grows with the
    /// clients actually seen.
    accounts: BTreeMap<ClientId, Account>,
    /// Only deposits can be disputed, so only deposits are kept. They may
    /// number in the billions, so this is chosen for memory over speed: a
    /// `BTreeMap` grows a node at a time and, with IDs in any order, uses
    /// 26–40% less memory than a `HashMap`, which also briefly doubles while
    /// it resizes. With no resize spike, peak memory tracks the deposit count,
    /// which is what a container memory limit needs. Lookups are 16–34%
    /// slower. Measured in docs/performance.md.
    deposits: BTreeMap<TransactionId, StoredDeposit>,
}

/// What a later dispute, resolve or chargeback needs to know about a deposit.
#[derive(Debug)]
struct StoredDeposit {
    client: ClientId,
    amount: Decimal,
    state: TransactionState,
}

/// Why a transaction was rejected. The engine is unchanged when this is
/// returned, and processing can continue with the next transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    /// The client's account refused the change.
    #[error(transparent)]
    Account(#[from] AccountError),
    /// A deposit reusing the ID of an earlier deposit. The spec guarantees
    /// IDs are unique, so this is a partner error: the first deposit is kept
    /// and this one is dropped.
    #[error("tx {0} is already used by an earlier deposit")]
    DuplicateDeposit(TransactionId),
    /// A dispute, resolve or chargeback referencing a tx that isn't a stored
    /// deposit: it doesn't exist, or it's a withdrawal.
    #[error("no deposit with tx {0}")]
    UnknownDeposit(TransactionId),
    /// A dispute, resolve or chargeback from a client who doesn't own the
    /// referenced deposit.
    #[error("tx {tx} belongs to client {owner}, not client {claimed_by}")]
    ClientMismatch {
        tx: TransactionId,
        owner: ClientId,
        claimed_by: ClientId,
    },
    /// The deposit isn't in a state that allows this event, e.g. resolving a
    /// deposit that isn't disputed.
    #[error(transparent)]
    InvalidTransition(#[from] InvalidTransition),
}

impl Engine {
    /// Applies one transaction.
    ///
    /// The client's account is created first if it doesn't exist, even if
    /// the transaction is then rejected.
    ///
    /// # Errors
    ///
    /// Returns an [`EngineError`] if the transaction is rejected. Nothing else
    /// changes when this happens.
    pub fn apply(&mut self, tx: Transaction) -> Result<(), EngineError> {
        let account = self.accounts.entry(tx.client).or_insert_with(|| {
            debug!("new account");
            Account::default()
        });
        match tx.kind {
            TransactionKind::Deposit { amount } => {
                Self::deposit(&mut self.deposits, account, tx, amount)?;
            }
            TransactionKind::Withdrawal { amount } => account.withdraw(amount)?,
            TransactionKind::Dispute => {
                Self::dispute_event(&mut self.deposits, account, tx, DisputeEvent::Dispute)?;
            }
            TransactionKind::Resolve => {
                Self::dispute_event(&mut self.deposits, account, tx, DisputeEvent::Resolve)?;
            }
            TransactionKind::Chargeback => {
                Self::dispute_event(&mut self.deposits, account, tx, DisputeEvent::Chargeback)?;
            }
        }
        log_applied(account);
        Ok(())
    }

    /// How many deposits are stored for possible disputes.
    pub fn stored_deposits(&self) -> usize {
        self.deposits.len()
    }

    /// Every account seen so far, sorted by client. Pass `.iter()` to
    /// [`write_accounts`](crate::output_writer::write_accounts).
    pub fn accounts(&self) -> &BTreeMap<ClientId, Account> {
        &self.accounts
    }

    /// Credits the account and stores the deposit so it can be disputed.
    ///
    /// Takes the maps separately from `self` so the account borrowed from
    /// one can be changed alongside the other.
    fn deposit(
        deposits: &mut BTreeMap<TransactionId, StoredDeposit>,
        account: &mut Account,
        tx: Transaction,
        amount: Decimal,
    ) -> Result<(), EngineError> {
        // Checked before crediting, so a dropped duplicate leaves the account
        // untouched.
        let Entry::Vacant(slot) = deposits.entry(tx.id) else {
            return Err(EngineError::DuplicateDeposit(tx.id));
        };
        account.deposit(amount)?;
        slot.insert(StoredDeposit {
            client: tx.client,
            amount,
            state: TransactionState::default(),
        });
        trace!(stored = deposits.len(), "deposit stored for disputes");
        Ok(())
    }

    /// Moves the referenced deposit through its dispute lifecycle and moves
    /// its funds to match.
    fn dispute_event(
        deposits: &mut BTreeMap<TransactionId, StoredDeposit>,
        account: &mut Account,
        tx: Transaction,
        event: DisputeEvent,
    ) -> Result<(), EngineError> {
        let deposit = deposits
            .get_mut(&tx.id)
            .ok_or(EngineError::UnknownDeposit(tx.id))?;
        if deposit.client != tx.client {
            return Err(EngineError::ClientMismatch {
                tx: tx.id,
                owner: deposit.client,
                claimed_by: tx.client,
            });
        }

        // Check the transition first, change the account, and only then store
        // the new state, so a rejected account change leaves both untouched.
        let next = deposit.state.apply(event)?;
        match event {
            DisputeEvent::Dispute => account.hold(deposit.amount)?,
            DisputeEvent::Resolve => account.release(deposit.amount)?,
            DisputeEvent::Chargeback => account.chargeback(deposit.amount)?,
        }
        debug!(from = %deposit.state, to = %next, "deposit state changed");
        deposit.state = next;
        Ok(())
    }
}

/// Logs that a transaction was applied, with the account's new balances, so a
/// run can be followed row by row with `--verbose`.
fn log_applied(account: &Account) {
    debug!(
        available = %account.available(),
        held = %account.held(),
        total = %account.total(),
        locked = account.is_locked(),
        "applied"
    );
}

#[cfg(test)]
mod tests {
    use rust_decimal_macros::dec;

    use super::*;
    use crate::transaction_state::TransactionState::*;

    fn tx(client: u16, tx: u32, kind: TransactionKind) -> Transaction {
        Transaction {
            client: ClientId(client),
            id: TransactionId(tx),
            kind,
        }
    }

    fn deposit(client: u16, id: u32, amount: Decimal) -> Transaction {
        tx(client, id, TransactionKind::Deposit { amount })
    }

    fn withdrawal(client: u16, id: u32, amount: Decimal) -> Transaction {
        tx(client, id, TransactionKind::Withdrawal { amount })
    }

    fn dispute(client: u16, id: u32) -> Transaction {
        tx(client, id, TransactionKind::Dispute)
    }

    fn resolve(client: u16, id: u32) -> Transaction {
        tx(client, id, TransactionKind::Resolve)
    }

    fn chargeback(client: u16, id: u32) -> Transaction {
        tx(client, id, TransactionKind::Chargeback)
    }

    /// Applies every transaction, failing the test if any is rejected.
    fn engine_with(txs: impl IntoIterator<Item = Transaction>) -> Engine {
        let mut engine = Engine::default();
        for t in txs {
            engine.apply(t).expect("setup transaction should apply");
        }
        engine
    }

    fn account(engine: &Engine, client: u16) -> &Account {
        &engine.accounts()[&ClientId(client)]
    }

    fn balances(engine: &Engine, client: u16) -> (Decimal, Decimal, Decimal, bool) {
        let a = account(engine, client);
        (a.available(), a.held(), a.total(), a.is_locked())
    }

    fn state(engine: &Engine, id: u32) -> TransactionState {
        engine.deposits[&TransactionId(id)].state
    }

    // Deposits and withdrawals

    #[test]
    fn deposits_and_withdrawals_update_available_and_total() {
        let engine = engine_with([
            deposit(1, 1, dec!(1.0)),
            deposit(2, 2, dec!(4.0)),
            deposit(1, 3, dec!(3.0)),
            withdrawal(1, 4, dec!(0.5)),
        ]);
        assert_eq!(balances(&engine, 1), (dec!(3.5), dec!(0), dec!(3.5), false));
        assert_eq!(balances(&engine, 2), (dec!(4), dec!(0), dec!(4), false));
    }

    #[test]
    fn withdrawal_with_insufficient_funds_is_rejected() {
        let mut engine = engine_with([deposit(2, 2, dec!(4.0))]);
        assert_eq!(
            engine.apply(withdrawal(2, 5, dec!(6.0))),
            Err(EngineError::Account(AccountError::InsufficientFunds))
        );
        assert_eq!(balances(&engine, 2), (dec!(4), dec!(0), dec!(4), false));
    }

    // 1.7: any row creates the account

    #[test]
    fn rejected_transaction_still_creates_the_account() {
        let mut engine = Engine::default();
        assert!(engine.apply(withdrawal(7, 1, dec!(1))).is_err());
        assert_eq!(balances(&engine, 7), (dec!(0), dec!(0), dec!(0), false));
    }

    #[test]
    fn dispute_of_unknown_tx_still_creates_the_account() {
        let mut engine = Engine::default();
        assert_eq!(
            engine.apply(dispute(7, 99)),
            Err(EngineError::UnknownDeposit(TransactionId(99)))
        );
        assert!(engine.accounts().contains_key(&ClientId(7)));
    }

    // Dispute lifecycle

    #[test]
    fn dispute_holds_the_deposit() {
        let engine = engine_with([deposit(1, 1, dec!(10)), dispute(1, 1)]);
        assert_eq!(balances(&engine, 1), (dec!(0), dec!(10), dec!(10), false));
        assert_eq!(state(&engine, 1), Disputed);
    }

    #[test]
    fn resolve_releases_the_hold() {
        let engine = engine_with([deposit(1, 1, dec!(10)), dispute(1, 1), resolve(1, 1)]);
        assert_eq!(balances(&engine, 1), (dec!(10), dec!(0), dec!(10), false));
        assert_eq!(state(&engine, 1), Resolved);
    }

    #[test]
    fn chargeback_reverses_the_deposit_and_locks() {
        let engine = engine_with([
            deposit(1, 1, dec!(10)),
            deposit(1, 2, dec!(5)),
            dispute(1, 1),
            chargeback(1, 1),
        ]);
        assert_eq!(balances(&engine, 1), (dec!(5), dec!(0), dec!(5), true));
        assert_eq!(state(&engine, 1), ChargedBack);
    }

    // 1.3: negative balances

    #[test]
    fn dispute_after_withdrawal_makes_available_negative() {
        let engine = engine_with([
            deposit(1, 1, dec!(10)),
            withdrawal(1, 2, dec!(10)),
            dispute(1, 1),
        ]);
        assert_eq!(balances(&engine, 1), (dec!(-10), dec!(10), dec!(0), false));
    }

    #[test]
    fn chargeback_after_withdrawal_leaves_the_client_owing() {
        let engine = engine_with([
            deposit(1, 1, dec!(10)),
            withdrawal(1, 2, dec!(10)),
            dispute(1, 1),
            chargeback(1, 1),
        ]);
        assert_eq!(balances(&engine, 1), (dec!(-10), dec!(0), dec!(-10), true));
    }

    // 1.1: a locked account rejects everything

    #[test]
    fn locked_account_rejects_all_later_transactions() {
        let mut engine = engine_with([
            deposit(1, 1, dec!(10)),
            deposit(1, 2, dec!(5)),
            dispute(1, 1),
            chargeback(1, 1),
        ]);
        let before = balances(&engine, 1);
        let locked = Err(EngineError::Account(AccountError::Locked));

        assert_eq!(engine.apply(deposit(1, 3, dec!(1))), locked);
        assert_eq!(engine.apply(withdrawal(1, 4, dec!(1))), locked);
        assert_eq!(engine.apply(dispute(1, 2)), locked);
        assert_eq!(balances(&engine, 1), before);
        // The rejected deposit wasn't stored, and tx 2 is still undisputed.
        assert!(!engine.deposits.contains_key(&TransactionId(3)));
        assert_eq!(state(&engine, 2), Processed);
    }

    #[test]
    fn locked_account_doesnt_affect_other_clients() {
        let mut engine = engine_with([deposit(1, 1, dec!(10)), dispute(1, 1), chargeback(1, 1)]);
        assert_eq!(engine.apply(deposit(2, 2, dec!(3))), Ok(()));
        assert_eq!(balances(&engine, 2), (dec!(3), dec!(0), dec!(3), false));
    }

    // 1.6: duplicate deposit IDs

    #[test]
    fn duplicate_deposit_id_keeps_the_first_and_drops_the_second() {
        let mut engine = engine_with([deposit(1, 1, dec!(10))]);
        assert_eq!(
            engine.apply(deposit(2, 1, dec!(50))),
            Err(EngineError::DuplicateDeposit(TransactionId(1)))
        );
        // Not credited, and the stored deposit is still client 1's 10.
        assert_eq!(balances(&engine, 2), (dec!(0), dec!(0), dec!(0), false));
        engine.apply(dispute(1, 1)).unwrap();
        assert_eq!(balances(&engine, 1), (dec!(0), dec!(10), dec!(10), false));
    }

    // 1.2: only deposits can be disputed

    #[test]
    fn withdrawals_cant_be_disputed() {
        let mut engine = engine_with([deposit(1, 1, dec!(10)), withdrawal(1, 2, dec!(4))]);
        assert_eq!(
            engine.apply(dispute(1, 2)),
            Err(EngineError::UnknownDeposit(TransactionId(2)))
        );
        assert_eq!(balances(&engine, 1), (dec!(6), dec!(0), dec!(6), false));
    }

    // 1.4: client mismatch

    #[test]
    fn dispute_from_another_client_is_rejected() {
        let mut engine = engine_with([deposit(1, 1, dec!(10)), deposit(2, 2, dec!(1))]);
        assert_eq!(
            engine.apply(dispute(2, 1)),
            Err(EngineError::ClientMismatch {
                tx: TransactionId(1),
                owner: ClientId(1),
                claimed_by: ClientId(2),
            })
        );
        assert_eq!(balances(&engine, 1), (dec!(10), dec!(0), dec!(10), false));
        assert_eq!(balances(&engine, 2), (dec!(1), dec!(0), dec!(1), false));
        assert_eq!(state(&engine, 1), Processed);
    }

    // Invalid transitions (the state machine itself is tested exhaustively in
    // transaction_state)

    #[test]
    fn resolve_without_dispute_is_rejected() {
        let mut engine = engine_with([deposit(1, 1, dec!(10))]);
        assert_eq!(
            engine.apply(resolve(1, 1)),
            Err(EngineError::InvalidTransition(InvalidTransition {
                from: Processed,
                event: DisputeEvent::Resolve,
            }))
        );
        assert_eq!(balances(&engine, 1), (dec!(10), dec!(0), dec!(10), false));
    }

    #[test]
    fn resolved_deposit_cant_be_disputed_again() {
        let mut engine = engine_with([deposit(1, 1, dec!(10)), dispute(1, 1), resolve(1, 1)]);
        assert!(matches!(
            engine.apply(dispute(1, 1)),
            Err(EngineError::InvalidTransition(_))
        ));
        assert_eq!(balances(&engine, 1), (dec!(10), dec!(0), dec!(10), false));
    }

    #[test]
    fn errors_have_readable_messages() {
        let mismatch = EngineError::ClientMismatch {
            tx: TransactionId(1),
            owner: ClientId(1),
            claimed_by: ClientId(2),
        };
        assert_eq!(
            mismatch.to_string(),
            "tx 1 belongs to client 1, not client 2"
        );
        assert_eq!(
            EngineError::UnknownDeposit(TransactionId(9)).to_string(),
            "no deposit with tx 9"
        );
    }
}
