# toy-payments

## Running

```sh
cargo run -- transactions.csv > accounts.csv
```

## Tracing

Pass `-v` / `--verbose` to print debug logs to stdout (debug builds only):

```sh
cargo run -- -v transactions.csv
```

Logs go to stdout, so don't redirect to a file when tracing is on, or the
logs will end up mixed in with the output.

## Assumptions

- Amounts in the input.csv don't contain regional specific thousand separators or other readability separators
