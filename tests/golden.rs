//! Golden-file tests: each case in `tests/data/<case>/` is an input file and
//! the exact output expected from it, plus the run summary counts and a
//! reader that fails partway.

use std::{fs, fs::File, path::Path};

use rstest::rstest;

/// Runs `tests/data/<case>/input.csv` through the full pipeline (parse, apply,
/// write) and compares the output with `tests/data/<case>/expected.csv`.
///
/// Output is sorted by client, so the comparison is exact.
#[rstest]
#[case::deposits_and_withdrawals("deposits_and_withdrawals")]
#[case::dispute_resolve("dispute_resolve")]
#[case::chargeback_locks_account("chargeback_locks_account")]
#[case::chargeback_after_withdrawal("chargeback_after_withdrawal")]
#[case::partner_errors_ignored("partner_errors_ignored")]
#[case::invalid_rows_skipped("invalid_rows_skipped")]
#[case::rejected_rows_create_accounts("rejected_rows_create_accounts")]
#[case::four_decimal_places("four_decimal_places")]
#[case::header_only("header_only")]
#[case::stray_quote("stray_quote")]
#[case::balance_limit("balance_limit")]
fn golden(#[case] case: &str) {
    let dir = Path::new("tests/data").join(case);
    let input = File::open(dir.join("input.csv")).expect("open input");
    let expected = fs::read_to_string(dir.join("expected.csv")).expect("read expected");

    let mut output = Vec::new();
    toy_payments::process(input, &mut output).expect("process");

    assert_eq!(String::from_utf8(output).expect("utf8"), expected);
}

/// Rows that didn't change an account are counted for the stderr summary.
#[rstest]
#[case::clean("dispute_resolve", 0, 0)]
#[case::partner_errors("partner_errors_ignored", 0, 7)]
#[case::invalid_rows("invalid_rows_skipped", 7, 0)]
#[case::stray_quote("stray_quote", 1, 0)]
#[case::balance_limit("balance_limit", 0, 2)]
fn summary_counts_skipped_and_ignored_rows(
    #[case] case: &str,
    #[case] invalid_rows: u64,
    #[case] ignored_transactions: u64,
) {
    let input = File::open(Path::new("tests/data").join(case).join("input.csv")).expect("open");
    let summary = toy_payments::process(input, std::io::sink()).expect("process");
    assert_eq!(
        summary,
        toy_payments::Summary {
            invalid_rows,
            ignored_transactions,
        }
    );
}

#[test]
fn run_errors_on_missing_file() {
    toy_payments::run(Path::new("tests/data/does-not-exist.csv")).expect_err("missing file");
}

/// Yields `data`, then fails, like a dropped connection or disk error partway
/// through the file.
struct FailsAfter<'a> {
    data: &'a [u8],
}

impl std::io::Read for FailsAfter<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.data.is_empty() {
            return Err(std::io::Error::other("connection reset"));
        }
        let n = self.data.len().min(buf.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

#[test]
fn read_failure_mid_file_fails_the_run_and_writes_nothing() {
    let input = FailsAfter {
        data: b"type, client, tx, amount\ndeposit, 1, 1, 1.0\ndeposit, 1, 2, 2.0\n",
    };
    let mut output = Vec::new();

    let err = toy_payments::process(input, &mut output).expect_err("read failure");

    assert!(format!("{err:#}").contains("connection reset"), "{err:#}");
    // Partial balances would look valid but be wrong, so nothing is written.
    assert!(
        output.is_empty(),
        "wrote: {}",
        String::from_utf8_lossy(&output)
    );
}
