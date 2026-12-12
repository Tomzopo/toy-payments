pub mod account;
pub mod engine;
pub mod ids;
pub mod input_parser;
pub mod output_writer;
pub mod transaction;
pub mod transaction_state;

use std::{
    fmt,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use anyhow::{Context, Result};
use tracing::*;

use crate::engine::Engine;

/// Processes the transactions in the CSV at `path` and writes the resulting
/// accounts to stdout.
///
/// # Errors
///
/// Returns an error if the file at `path` can't be opened or read, or if
/// writing to stdout fails.
///
/// Invalid rows and rejected transactions are not errors: they're logged and
/// skipped, and processing continues with the next row.
pub fn run(path: &Path) -> Result<Summary> {
    let file = File::open(path).with_context(|| format!("couldn't open {}", path.display()))?;
    process(file, io::stdout().lock())
}

/// Streams transactions from `input` through a fresh [`Engine`], then writes
/// every account to `output` as CSV.
///
/// Rows are read and applied one at a time, so memory grows with the number of
/// clients and deposits, not the size of the input.
///
/// # Errors
///
/// Returns an error if reading `input` fails partway (nothing is written, as
/// partial balances would look valid but be wrong) or if writing to `output`
/// fails. Invalid rows and rejected transactions are logged and skipped, as in
/// [`run`], and counted in the returned [`Summary`].
pub fn process(input: impl Read, output: impl Write) -> Result<Summary> {
    let mut engine = Engine::default();
    let mut summary = Summary::default();

    for row in input_parser::read_transactions(input) {
        let tx = match row {
            Ok(tx) => tx,
            Err(err) if err.is_read_failure() => {
                return Err(err).context("couldn't read input");
            }
            Err(err) => {
                warn!(%err, "skipping invalid row");
                summary.invalid_rows += 1;
                continue;
            }
        };
        let (client, id) = (tx.client, tx.tx);
        match engine.apply(tx) {
            Ok(()) => debug!(%client, tx = %id, "applied transaction"),
            Err(err) => {
                warn!(%client, tx = %id, %err, "ignoring transaction");
                summary.ignored_transactions += 1;
            }
        }
    }

    output_writer::write_accounts(output, engine.accounts()).context("couldn't write accounts")?;
    Ok(summary)
}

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
