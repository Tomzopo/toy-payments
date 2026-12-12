//! Runs the compiled binary the way it's invoked for grading
//! (`toy-payments transactions.csv > accounts.csv`), covering what the golden
//! tests skip by calling `process()` directly: argument parsing, opening the
//! file, the real stdout, and the exit code.

use std::{
    fs,
    process::{Command, Output},
};

fn toy_payments(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_toy-payments"))
        .args(args)
        .output()
        .expect("run binary")
}

fn expected(case: &str) -> String {
    fs::read_to_string(format!("tests/data/{case}/expected.csv")).expect("read expected")
}

fn stdout(out: &Output) -> &str {
    std::str::from_utf8(&out.stdout).expect("utf8 stdout")
}

fn stderr(out: &Output) -> &str {
    std::str::from_utf8(&out.stderr).expect("utf8 stderr")
}

#[test]
fn clean_input_writes_accounts_and_nothing_to_stderr() {
    let out = toy_payments(&["tests/data/dispute_resolve/input.csv"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), expected("dispute_resolve"));
    assert_eq!(stderr(&out), "");
}

#[test]
fn skipped_rows_are_summarised_on_stderr_without_verbose() {
    // Client 2's withdrawal is rejected for insufficient funds.
    let out = toy_payments(&["tests/data/deposits_and_withdrawals/input.csv"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), expected("deposits_and_withdrawals"));
    assert_eq!(
        stderr(&out),
        "toy-payments: skipped 0 invalid rows, ignored 1 transaction (run a debug build with \
         --verbose for details)\n"
    );
}

#[test]
fn verbose_logs_go_to_stderr_and_leave_stdout_clean() {
    let out = toy_payments(&["-v", "tests/data/partner_errors_ignored/input.csv"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), expected("partner_errors_ignored"));
    // Logging is compiled out of release builds, so only check it when present.
    if cfg!(debug_assertions) {
        assert!(stderr(&out).contains("ignoring transaction"));
    }
}

#[test]
fn verbosity_levels_add_detail() {
    let input = "tests/data/dispute_resolve/input.csv";
    let debug = toy_payments(&["-v", input]);
    let trace = toy_payments(&["-vv", input]);
    for out in [&debug, &trace] {
        assert!(out.status.success(), "stderr: {}", stderr(out));
        assert_eq!(stdout(out), expected("dispute_resolve"));
    }
    if cfg!(debug_assertions) {
        // -v: each transaction, its balances and dispute state changes.
        assert!(stderr(&debug).contains("applied"));
        assert!(stderr(&debug).contains("deposit state changed"));
        assert!(!stderr(&debug).contains("read row"));
        // -vv: also each raw row.
        assert!(stderr(&trace).contains("read row"));
    }
}

#[test]
fn missing_file_fails_with_an_error_and_no_output() {
    let out = toy_payments(&["tests/data/does-not-exist.csv"]);
    assert!(!out.status.success());
    assert_eq!(stdout(&out), "");
    assert!(
        stderr(&out).contains("couldn't open"),
        "stderr: {}",
        stderr(&out)
    );
}

#[test]
fn missing_argument_fails_with_usage_and_no_output() {
    let out = toy_payments(&[]);
    assert!(!out.status.success());
    assert_eq!(stdout(&out), "");
    assert!(stderr(&out).contains("Usage"), "stderr: {}", stderr(&out));
}
