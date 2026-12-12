# toy-payments

## Running

```sh
cargo run -- transactions.csv > accounts.csv
```

## Tracing

Pass `-v` / `--verbose` to print debug logs to stderr (debug builds only):

```sh
cargo run -- -v transactions.csv > accounts.csv
```

Logs go to stderr, so stdout only ever carries the accounts CSV and can be
redirected safely with tracing on.

## Assumptions

- Amounts in the input.csv don't contain regional specific thousand separators or other readability separators
- Invalid rows (unknown type, bad amount, wrong column count etc.) are skipped rather than stopping the whole run. Currently skipped rows are only logged if `--verbose` is enabled. Typically alert or handle differently
- A transaction whose dispute has been resolved can't be disputed again. Resolution is final, which stops a client repeatedly disputing the same deposit to keep funds held. Real card networks allow a transaction to be presented again, so this is a deliberate simplification
