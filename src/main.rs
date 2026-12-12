use std::{io::IsTerminal, path::PathBuf};

use anyhow::Result;
use clap::Parser;

#[derive(Parser)]
struct Args {
    input: PathBuf,

    /// Print debug logs to stderr (debug builds only)
    #[arg(short, long)]
    verbose: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();

    if args.verbose {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(std::io::stderr)
            .with_ansi(std::io::stderr().is_terminal())
            .init();
    }

    let summary = toy_payments::run(&args.input)?;
    // Always reported (not just with -v), since logging is compiled out of
    // release builds and skipped rows would otherwise go unnoticed. One line,
    // so a bad file can't flood stderr.
    if !summary.is_clean() {
        eprintln!("toy-payments: {summary} (run a debug build with --verbose for details)");
    }
    Ok(())
}
