//! The dispute lifecycle of a stored deposit.
//!
//! ```text
//! Processed --dispute--> Disputed --resolve----> Resolved
//!                                 --chargeback--> ChargedBack
//! ```
//!
//! Every other combination is an [`InvalidTransition`], which the engine logs
//! and ignores ("an error on our partner's side"). `Resolved` and
//! `ChargedBack` are final: a resolved transaction can't be disputed again.
//!
//! This only decides whether a transition is allowed. Moving funds between
//! `available` and `held` is the account's job.

use std::{error, fmt};

/// Where a stored deposit is in its dispute lifecycle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TransactionState {
    /// Applied normally, never disputed.
    #[default]
    Processed,
    /// Under dispute: its amount is held.
    Disputed,
    /// The dispute ended in the client's favour. Final.
    Resolved,
    /// The dispute ended in a reversal. Final.
    ChargedBack,
}

/// A row that moves a transaction through its dispute lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisputeEvent {
    Dispute,
    Resolve,
    Chargeback,
}

/// `event` isn't allowed when a transaction is in state `from`, e.g. resolving
/// a transaction that isn't under dispute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidTransition {
    pub from: TransactionState,
    pub event: DisputeEvent,
}

impl TransactionState {
    /// The state after `event`, or an error if `event` isn't allowed from this
    /// state. `self` is unchanged either way, so the caller decides whether to
    /// store the new state.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidTransition`] for any transition not in the module's
    /// diagram.
    pub fn apply(self, event: DisputeEvent) -> Result<Self, InvalidTransition> {
        use DisputeEvent::*;
        use TransactionState::*;

        // No catch-all arm: adding a state or event fails to compile until
        // every new combination is explicitly allowed or rejected here.
        match (self, event) {
            (Processed, Dispute) => Ok(Disputed),
            (Disputed, Resolve) => Ok(Resolved),
            (Disputed, Chargeback) => Ok(ChargedBack),

            (Processed, Resolve | Chargeback)
            | (Disputed, Dispute)
            | (Resolved | ChargedBack, Dispute | Resolve | Chargeback) => {
                Err(InvalidTransition { from: self, event })
            }
        }
    }
}

impl fmt::Display for TransactionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Processed => "processed",
            Self::Disputed => "disputed",
            Self::Resolved => "resolved",
            Self::ChargedBack => "charged back",
        })
    }
}

impl fmt::Display for DisputeEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Dispute => "dispute",
            Self::Resolve => "resolve",
            Self::Chargeback => "chargeback",
        })
    }
}

impl fmt::Display for InvalidTransition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "can't {} a transaction that is {}",
            self.event, self.from
        )
    }
}

impl error::Error for InvalidTransition {}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{DisputeEvent::*, TransactionState::*, *};

    /// Every state × event combination. `None` means the transition is
    /// invalid.
    #[rstest]
    #[case::processed_dispute(Processed, Dispute, Some(Disputed))]
    #[case::processed_resolve(Processed, Resolve, None)]
    #[case::processed_chargeback(Processed, Chargeback, None)]
    #[case::disputed_dispute_again(Disputed, Dispute, None)]
    #[case::disputed_resolve(Disputed, Resolve, Some(Resolved))]
    #[case::disputed_chargeback(Disputed, Chargeback, Some(ChargedBack))]
    #[case::resolved_cant_be_redisputed(Resolved, Dispute, None)]
    #[case::resolved_resolve_again(Resolved, Resolve, None)]
    #[case::resolved_chargeback(Resolved, Chargeback, None)]
    #[case::charged_back_dispute(ChargedBack, Dispute, None)]
    #[case::charged_back_resolve(ChargedBack, Resolve, None)]
    #[case::charged_back_chargeback_again(ChargedBack, Chargeback, None)]
    fn transitions(
        #[case] from: TransactionState,
        #[case] event: DisputeEvent,
        #[case] expected: Option<TransactionState>,
    ) {
        let result = from.apply(event);
        match expected {
            Some(to) => assert_eq!(result, Ok(to)),
            None => assert_eq!(result, Err(InvalidTransition { from, event })),
        }
    }

    #[test]
    fn new_transactions_start_processed() {
        assert_eq!(TransactionState::default(), Processed);
    }

    #[test]
    fn invalid_transition_message_names_the_event_and_state() {
        let err = Resolved.apply(Dispute).unwrap_err();
        assert_eq!(
            err.to_string(),
            "can't dispute a transaction that is resolved"
        );
    }
}
