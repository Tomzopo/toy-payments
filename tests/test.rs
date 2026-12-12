use std::{fs, fs::File, path::Path};

use rstest::rstest;

/// Runs `tests/data/<case>/input.csv` through the full pipeline (parse, apply,
/// write) and compares the output with `tests/data/<case>/expected.csv`.
///
/// Output is sorted by client, so the comparison is exact.
#[rstest]
#[case::spec_example("spec_example")]
#[case::dispute_resolve("dispute_resolve")]
#[case::chargeback_locks_account("chargeback_locks_account")]
#[case::chargeback_after_withdrawal("chargeback_after_withdrawal")]
#[case::partner_errors_ignored("partner_errors_ignored")]
#[case::invalid_rows_skipped("invalid_rows_skipped")]
#[case::rejected_rows_create_accounts("rejected_rows_create_accounts")]
#[case::four_decimal_places("four_decimal_places")]
#[case::header_only("header_only")]
fn golden(#[case] case: &str) {
    let dir = Path::new("tests/data").join(case);
    let input = File::open(dir.join("input.csv")).expect("open input");
    let expected = fs::read_to_string(dir.join("expected.csv")).expect("read expected");

    let mut output = Vec::new();
    toy_payments::process(input, &mut output).expect("process");

    assert_eq!(String::from_utf8(output).expect("utf8"), expected);
}

#[test]
fn run_errors_on_missing_file() {
    toy_payments::run(Path::new("tests/data/does-not-exist.csv")).expect_err("missing file");
}
