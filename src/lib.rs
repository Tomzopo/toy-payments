pub mod transaction;

use std::path::Path;

use anyhow::Result;
use tracing::*;

pub fn run(input: &Path) -> Result<()> {
    debug!("{}", input.display());
    Ok(())
}
