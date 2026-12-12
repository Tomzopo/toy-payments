//! Wires the pieces together: parse each row, apply it, count what was
//! skipped, then write the accounts.

use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use anyhow::{Context, Result};
use tracing::{debug, debug_span, field, warn};

use crate::{engine::Engine, input_parser, output_writer, summary::Summary};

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
    debug!(path = %path.display(), "reading transactions");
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
        // Tags every log line from applying this row with the row it came
        // from.
        let _row = debug_span!(
            "tx",
            kind = %tx.kind.name(),
            client = %tx.client,
            tx = %tx.id,
            amount = tx.kind.amount().map(field::display),
        )
        .entered();
        if let Err(err) = engine.apply(tx) {
            warn!(%err, "ignoring transaction");
            summary.ignored_transactions += 1;
        }
    }

    debug!(
        accounts = engine.accounts().len(),
        stored_deposits = engine.stored_deposits(),
        invalid_rows = summary.invalid_rows,
        ignored_transactions = summary.ignored_transactions,
        "finished reading, writing accounts"
    );
    output_writer::write_accounts(output, engine.accounts()).context("couldn't write accounts")?;
    Ok(summary)
}
