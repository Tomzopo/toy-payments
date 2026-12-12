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
fn writes_accounts_to_stdout_and_nothing_else() {
    let out = toy_payments(&["tests/data/spec_example/input.csv"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), expected("spec_example"));
    assert_eq!(stderr(&out), "");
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
