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

    toy_payments::run(&args.input)
}
