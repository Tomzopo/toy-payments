//! What a run skipped, reported even when logging is compiled out.

use std::fmt;

/// Counts of rows that didn't change any account, so a run reports them even
/// in release builds, where per-row logging is compiled out.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// Rows that couldn't be parsed into a transaction.
    pub invalid_rows: u64,
    /// Parsed transactions the engine rejected (insufficient funds, locked
    /// account, unknown or mismatched tx, invalid dispute step).
    pub ignored_transactions: u64,
}

impl Summary {
    /// Every row was a valid transaction and was applied.
    pub fn is_clean(&self) -> bool {
        self.invalid_rows == 0 && self.ignored_transactions == 0
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn plural(n: u64, word: &str) -> String {
            format!("{n} {word}{}", if n == 1 { "" } else { "s" })
        }
        write!(
            f,
            "skipped {}, ignored {}",
            plural(self.invalid_rows, "invalid row"),
            plural(self.ignored_transactions, "transaction"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_message_handles_singular_and_plural() {
        let summary = |invalid_rows, ignored_transactions| Summary {
            invalid_rows,
            ignored_transactions,
        };
        assert_eq!(
            summary(1, 1).to_string(),
            "skipped 1 invalid row, ignored 1 transaction"
        );
        assert_eq!(
            summary(0, 6).to_string(),
            "skipped 0 invalid rows, ignored 6 transactions"
        );
    }

    #[test]
    fn clean_only_when_nothing_was_skipped_or_ignored() {
        assert!(Summary::default().is_clean());
        assert!(
            !Summary {
                invalid_rows: 1,
                ..Summary::default()
            }
            .is_clean()
        );
        assert!(
            !Summary {
                ignored_transactions: 1,
                ..Summary::default()
            }
            .is_clean()
        );
    }
}
