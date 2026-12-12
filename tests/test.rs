use std::path::Path;

#[test]
fn run_exits_cleanly() {
    toy_payments::run(Path::new("transactions.csv")).expect("run returned an error");
}
