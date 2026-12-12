use std::{io::IsTerminal, path::PathBuf};

use anyhow::Result;
use clap::Parser;

#[derive(Parser)]
struct Args {
    input: PathBuf,

    /// Log to stderr: -v for each transaction and balance change, -vv to also
    /// trace each raw row (debug builds only)
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
}

fn main() -> Result<()> {
    let args = Args::parse();

    if args.verbose > 0 {
        let level = if args.verbose == 1 {
            tracing::Level::DEBUG
        } else {
            tracing::Level::TRACE
        };
        tracing_subscriber::fmt()
            .with_max_level(level)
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
