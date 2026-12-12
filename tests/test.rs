use std::path::Path;

#[test]
fn run_exits_cleanly() {
    toy_payments::run(Path::new("tests/data/transactions.csv")).expect("run returned an error");
}

#[test]
fn run_errors_on_missing_file() {
    toy_payments::run(Path::new("tests/data/does-not-exist.csv")).expect_err("missing file");
}
