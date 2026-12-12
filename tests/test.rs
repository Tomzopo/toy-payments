#[test]
fn run_exits_cleanly() {
    toy_payments::run().expect("run returned an error");
}
