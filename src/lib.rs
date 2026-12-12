pub mod account;
pub mod ids;
pub mod input_parser;
pub mod output_writer;
pub mod transaction;
pub mod transaction_state;

use std::{fs::File, path::Path};

use anyhow::{Context, Result};
use tracing::*;

/// Reads and processes the transactions in the CSV at `path`.
///
/// # Errors
///
/// Returns an error if the file at `path` can't be opened.
///
/// Invalid rows are not errors: they're logged and skipped, and processing
/// continues with the next row.
pub fn run(path: &Path) -> Result<()> {
    let file = File::open(path).with_context(|| format!("couldn't open {}", path.display()))?;

    for row in input_parser::read_transactions(file) {
        match row {
            Ok(tx) => debug!(?tx, "read transaction"),
            Err(err) => warn!(%err, "skipping invalid row"),
        }
    }

    Ok(())
}
