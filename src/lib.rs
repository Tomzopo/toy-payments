pub mod account;
pub mod engine;
pub mod ids;
pub mod input_parser;
pub mod output_writer;
pub mod transaction;
pub mod transaction_state;

use std::{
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
pub fn run(path: &Path) -> Result<()> {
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
/// [`run`].
pub fn process(input: impl Read, output: impl Write) -> Result<()> {
    let mut engine = Engine::default();

    for row in input_parser::read_transactions(input) {
        let tx = match row {
            Ok(tx) => tx,
            Err(err) if err.is_read_failure() => {
                return Err(err).context("couldn't read input");
            }
            Err(err) => {
                warn!(%err, "skipping invalid row");
                continue;
            }
        };
        let (client, id) = (tx.client, tx.tx);
        match engine.apply(tx) {
            Ok(()) => debug!(%client, tx = %id, "applied transaction"),
            Err(err) => warn!(%client, tx = %id, %err, "ignoring transaction"),
        }
    }

    output_writer::write_accounts(output, engine.accounts()).context("couldn't write accounts")
}
