# toy-payments

A toy payments engine. It reads a CSV of deposits, withdrawals, disputes,
resolves and chargebacks, applies them to client accounts, and writes each
account's final state as CSV.

## Running

Requires Rust 1.85+.

```sh
cargo run -- transactions.csv > accounts.csv
```

Output is sorted by client:

```text
client,available,held,total,locked
1,3.5000,0.0000,3.5000,false
2,4.0000,0.0000,4.0000,false
```

If any rows were skipped, a summary goes to stderr:

```text
toy-payments: skipped 0 invalid rows, ignored 1 transaction (run a debug build with --verbose for details)
```

`-v` / `--verbose` logs each skipped row and its reason to stderr. Logging is
only available in debug builds.

### Tests

```sh
cargo test
cargo test --release --test large_data -- --ignored   # 5M-row checks
```

CI runs these on Linux and macOS, plus Clippy and rustfmt.

### Performance

```sh
cargo run --release --example large_file   # speed and peak memory
cargo +nightly bench                       # per-stage timings
```

Results are in [docs/performance.md](docs/performance.md).

## Design

```text
input.csv ──> input_parser ──> Transaction ──> Engine ──> output_writer ──> stdout
                                                 │
                                      Account + StoredDeposit
```

| Module              | Role                                                |
| ------------------- | --------------------------------------------------- |
| `pipeline`          | `run` and `process`: the main loop                  |
| `summary`           | Counts of skipped rows                              |
| `input_parser`      | CSV rows to `Transaction`s, one `Result` per row    |
| `transaction`       | `Transaction` and the row rules                     |
| `ids`               | `ClientId` and `TransactionId`                      |
| `account`           | Balances, and the only code that changes them       |
| `transaction_state` | Dispute lifecycle of a deposit                      |
| `engine`            | Applies each transaction to its account and deposit |
| `output_writer`     | Accounts to CSV                                     |

### Dependencies

| Crate                                 | Why                                                     |
| ------------------------------------- | ------------------------------------------------------- |
| `csv`                                 | Streaming CSV reading and writing                       |
| `serde`                               | Typed row parsing                                       |
| `rust_decimal`                        | Exact decimal amounts (floats drift)                    |
| `anyhow`                              | Context on fatal errors                                 |
| `thiserror`                           | Error messages on each variant                          |
| `clap`                                | Command-line arguments                                  |
| `tracing`, `tracing-subscriber`       | Debug logging to stderr, compiled out of release builds |
| `rstest`, `rust_decimal_macros` (dev) | Table-driven tests, `dec!` literals                     |

## Correctness

The type system rules out several bugs:

- `total` is calculated from `available + held`, never stored, so it can't
  drift.
- The dispute lifecycle is a state machine that matches every state × event
  pair with no catch-all, so adding one won't compile until it's handled.
- Rows that break the rules (e.g. a deposit without an amount) fail at parse
  time, so a `Transaction` is always valid.
- `ClientId` and `TransactionId` are distinct types.
- Amounts are parsed straight into `Decimal`, never through floats.

Tests:

- **Unit tests** for every account operation, all 12 state × event pairs,
  and each rule in [Assumptions](#assumptions).
- **Golden files** in [`tests/data/`](tests/data): an input and its exact
  expected output for each scenario.
- **CLI tests** in [`tests/cli.rs`](tests/cli.rs) run the built binary.
- **Large-data tests** in [`tests/large_data.rs`](tests/large_data.rs) generate
  realistic and hostile files and check them against a separate reference
  model that shares no code with the crate.

## Safety and errors

- **No panics on input.** Clippy denies `unwrap`, `expect` and `panic!`
  outside tests.
- **No `unsafe`**, except a counting allocator in the measurement example.
- **Balances are capped at ±10²⁰.** Beyond ~7.9 × 10²⁴, `Decimal` silently
  rounds instead of failing. The cap keeps every balance exact.
- **Changes are all-or-nothing.** A rejected transaction changes nothing.
- **A bad row is skipped, but a failed read stops the run.** A bad row loses
  one known transaction, which is logged and counted. An I/O error partway
  through (e.g. a disk or network failure) loses an unknown number of the
  rows after it. So the run fails and writes nothing, rather than output that
  looks complete but isn't. Failing to open the input or write the output
  also stops the run.

## Efficiency

- **Streaming:** rows are read one at a time. The file is never loaded
  whole.
- **Memory** grows with stored deposits, not file size. Only deposits can
  be disputed, so nothing else is kept.
- **`BTreeMap` for accounts:** sorted output with no extra sort.
- **`BTreeMap` for deposits:** 26–40% less memory than a `HashMap`, and no
  resize spike that could push past a container's memory limit, at the cost
  of some throughput.
  [Details](docs/performance.md#deposits-btreemap-over-hashmap).
- **Measured:** 1.2–2.3M rows/s; 10M rows in ~6 s with a 295 MB peak.
- **Concurrency:** an `Engine` has no global state, so a server could run one
  per stream.

### Limits

- **Stored deposits are unbounded.** In the worst case (every `u32` ID a
  deposit) that's ~160 GB. Production would use a dispute window or an
  on-disk store.
- **Clients must stay on one stream** if streams run in parallel.
- **Rejections are only counted** in release builds. Production would send
  them to metrics.

## Assumptions

### Input

- The first line is the header. Header names and transaction types are
  case-insensitive.
- Whitespace around fields is trimmed.
- Quotes aren't special, so a stray `"` only invalidates its own row.
- Disputes, resolves and chargebacks may leave the amount empty or off.
- More than 4 columns is invalid, so `1,000.00` can't be misread as `1`.
- Amounts use `.` as the decimal point. `+5`, `.5`, `5.`, `1e3` and `1_000`
  are also accepted. Regional formats (`1,5`, `1.000,50`, `1 000`, `$5`) are
  invalid.
- Amounts are rounded to 4 decimal places, half-to-even.
- Deposit and withdrawal amounts must be positive.
- Invalid rows are skipped and logged. They don't create, lock or change an
  account, since none of their fields can be trusted.

### Accounts

- Any valid row creates the client's account, even if it's rejected.
- Only available funds can be withdrawn.
- Balances can go negative, e.g. a chargeback on funds already withdrawn.
  The client owes the money.
- A chargeback locks the account, and it rejects everything after.

### Disputes

- Only deposits can be disputed.
- A client can only dispute their own deposits.
- Resolved and charged-back deposits are final and can't be disputed again.
- Disputes, resolves and chargebacks that don't apply are ignored and
  logged.

### Transaction IDs

- IDs are assumed unique. A deposit reusing an earlier deposit's ID is
  rejected, keeping the first.

## AI usage

I used Claude Code with Claude Opus 5.5 as a pair programmer, working from
my direction:

- **I set up the initial structure** (the CLI, transaction types, amount
  parsing and the streaming input parser) with small, closely directed help,
  until I had a feel for the design I wanted.
- **Design and decisions were mine.** I set the goals (correctness through
  types, streaming, server-ready, clean stdout), chose each business rule in
  [Assumptions](#assumptions), and made the trade-offs, e.g. memory over
  throughput for deposits, rejecting extra columns, and capping balances.
- **Claude wrote much of the later code, tests and docs** from that
  direction: the test generator and reference model, benchmarks, refactors,
  and drafts of this README.
- **The large-file example and the benchmarks were very heavily AI
  written** (`examples/large_file.rs` and `benches/throughput.rs`). I added
  them to smoke-test my design at scale and out of interest, not as a core
  part of the solution. They did inform one decision: their memory
  measurements are why deposits are stored in a `BTreeMap` rather than a
  `HashMap`.
- **I reviewed every change** through a pull request before merging, and
  pushed back where I disagreed.
- **Claims are checked, not trusted.** Behaviour is pinned by unit, golden
  and large-data tests. Mutation checks (deliberately breaking the engine)
  confirmed the tests catch real bugs, and performance figures come from
  runs you can reproduce.
- **I also ran a separate review** in Claude on the web, with access to the
  repo, and brought its findings back here. It caught a stray quote
  swallowing later rows, a mid-file read failure being treated as a bad row,
  and Decimal rounding near its limit, which led to `quoting(false)`, the
  fatal read error and the balance cap.
