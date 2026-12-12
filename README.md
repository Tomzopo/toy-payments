# toy-payments

A toy payments engine. It reads a CSV of transactions (deposits, withdrawals,
disputes, resolves and chargebacks), applies them to client accounts, and
writes the final state of every account as CSV.

## Running

Requires Rust 1.85 or newer (edition 2024).

```sh
cargo run -- transactions.csv > accounts.csv
```

The input file is the only argument. Accounts are written to stdout, sorted by
client:

```text
client,available,held,total,locked
1,3.5000,0.0000,3.5000,false
2,4.0000,0.0000,4.0000,false
```

### Logging

Pass `-v` / `--verbose` to log to stderr (debug builds only; logging is
compiled out of release builds):

```sh
cargo run -- -v transactions.csv > accounts.csv
```

Every skipped row and rejected transaction is logged at `WARN` with the reason,
e.g. `ignoring transaction client=2 tx=1 err=tx 1 belongs to client 1, not
client 2`. Logs go to stderr, so stdout only ever carries the accounts CSV.

Without `--verbose`, and in release builds, a run that skipped anything still
prints one summary line to stderr, so problems are never silent:

```text
toy-payments: skipped 0 invalid rows, ignored 1 transaction (run a debug build with --verbose for details)
```

### Tests

```sh
cargo test
cargo test --release --test large_data -- --ignored   # 5M-row checks, ~10 s
```

### Performance

Speed and peak memory on large files (stable Rust):

```sh
cargo run --release --example large_file                # 1M and 10M rows
cargo run --release --example large_file -- 50000000    # any row counts
cargo run --release --example large_file -- input.csv   # an existing file
cargo run --release --example large_file -- all 10000000 # every scenario
cargo run --release --example large_file -- deposits 50000000
```

Row counts generate a seeded CSV in the temp directory (deleted afterwards).
Each file is processed once from disk, and peak heap is measured exactly by a
counting allocator. A scenario name applies to the counts after it:

| Scenario | Rows | Worst case for |
|---|---|---|
| `realistic` (default) | mostly deposits and withdrawals, some disputes and resolves, rare chargebacks | – |
| `deposits` | every row a deposit with a new tx ID, over every client | memory: every row is stored |
| `disputes` | half deposits, then disputes and resolves of random earlier deposits | lookups: random access into a large map |
| `hostile` | every partner error and invalid-row kind, mixed-case types, padded fields, amounts up to 10¹² | correctness, and the rejection paths |

Per-stage timings (parse, engine, full pipeline) use the built-in benchmark
harness, which needs nightly:

```sh
cargo +nightly bench            # all stages at 1k, 100k and 1M rows
cargo +nightly bench engine     # filter by name, e.g. a stage or rows_1m
```

## Design

```text
input.csv ──> input_parser ──> Transaction ──> Engine ──> output_writer ──> stdout
                 (stream)                       │
                                    Account   + StoredDeposit
                                    (balances)  (TransactionState)
```

| Module | Responsibility |
|---|---|
| `input_parser` | Streams CSV rows into `Transaction`s, one `Result` per row |
| `transaction` | `Transaction` and `TransactionKind`, and the row rules (which kinds need an amount, amounts must be positive) |
| `ids` | `ClientId` and `TransactionId` |
| `account` | One client's balances, and the only code that changes them |
| `transaction_state` | The dispute lifecycle of a deposit |
| `engine` | Routes each transaction to the right account and stored deposit |
| `output_writer` | Writes accounts as CSV with 4 decimal places |

`lib.rs` exposes `process(impl Read, impl Write)`, the whole pipeline. `run`
wraps it with a file and stdout.

## Correctness

### Using the type system

- **`total` can't disagree with `available + held`.** `Account` stores only
  `available` and `held`; `total()` is calculated. Its fields are private, so
  balances only change through methods that keep them consistent.
- **The dispute lifecycle is a state machine the compiler checks.** A deposit
  is `Processed`, `Disputed`, `Resolved` or `ChargedBack`, and
  `TransactionState::apply` lists every state × event combination with no
  catch-all arm. Adding a state or event won't compile until every new
  combination is explicitly allowed or rejected.
- **Only dispute events reach the state machine.** It takes a three-variant
  `DisputeEvent`, so a deposit or withdrawal can't be passed to it.
- **Rows that break the rules never become transactions.** A deposit or
  withdrawal without an amount, or a dispute with one, is rejected while
  parsing, so `TransactionKind::Deposit { amount }` always has an amount and
  `Dispute` never does.
- **Client and transaction IDs can't be swapped.** `ClientId(u16)` and
  `TransactionId(u32)` are distinct types.
- **Amounts never pass through floating point.** They're parsed from text
  straight into `rust_decimal::Decimal`.

### Testing

- **Unit tests** for each module, including:
  - every `Account` operation, its rejections, and that a rejected change
    leaves the account untouched;
  - all 12 state × event combinations of the state machine;
  - one or more engine tests per business rule in [Assumptions](#assumptions).
- **Golden-file tests** in [`tests/data/`](tests/data). Each case is an
  `input.csv` and the exact `expected.csv`, run through the whole pipeline:
  deposits and withdrawals, dispute then resolve, a chargeback locking an account,
  the withdraw-then-chargeback fraud case, every kind of partner error,
  invalid rows, a stray quote, rejected rows still creating accounts,
  precision, and an empty input. A further test feeds a reader that fails
  partway and checks the run fails without writing anything.
- **Large-data tests** in [`tests/large_data.rs`](tests/large_data.rs).
  Seeded 100k-row files of every scenario above, realistic and hostile also
  over just 50 clients (thousands of interleaved transactions each), are
  checked against an independent reference model. The model shares no code with the crate: it
  splits rows by hand, keeps amounts as integer ten-thousandths, and applies
  the rules as plainly as possible. Every account's final balances, the
  numbers of invalid and rejected rows, and output invariants (sorted clients, 4 decimal
  places, `total = available + held`) must match. The test also fails if the
  data stops exercising chargebacks, locked accounts, insufficient funds or
  negative balances. 5M-row versions are `#[ignore]`d locally and run in CI
  in release mode.

## Safety and error handling

- **No panics on input.** Clippy denies `unwrap`, `expect`, `panic!`, `todo!`
  and `unimplemented!` outside tests. The one justified `expect` (the CSV
  reader always gives a record a position) carries an
  `#[expect(..., reason = "...")]` explaining why.
- **No `unsafe` in the program.** `unsafe` is denied everywhere. The only
  exception is the counting allocator in the `large_file` measurement tool,
  which can't be written without it and only forwards to the system
  allocator.
- **Overflow is an error, not a crash.** `Decimal`'s `+` panics on overflow, so
  every balance change uses checked arithmetic and is rejected if it, or the
  resulting total, wouldn't fit.
- **Every change is all-or-nothing.** If an account or the state machine
  rejects a change, nothing is modified. A dispute checks the deposit exists,
  the client owns it and the transition is allowed, then changes the account,
  and only then records the new state.
- **Bad rows don't stop the run.** Errors are split by scope:
  - a malformed row or rule-breaking transaction is a per-row error: logged,
    skipped, and processing continues;
  - only failing to open or read the input, or to write the output, ends the
    run with a non-zero exit code. A read failure partway through (e.g. a disk
    or network error) writes nothing, since partial balances would look valid
    but be wrong.

  Public functions that return `Result` document when they fail under
  `# Errors`, enforced by Clippy.

## Efficiency

- **Streaming.** Rows are read and applied one at a time, reusing a single
  record buffer, so the input is never loaded into memory.
- **Memory grows with what later rows can need, not the input size:**
  - **Accounts:** at most 65,536 (`u16` client IDs), a few MB at most.
  - **Deposits:** only deposits can be disputed, so only they are stored
    (client, amount and state). Withdrawals and dispute rows are dropped once
    applied.
- **Data structures:**
  - **Accounts use a `BTreeMap`.** With at most 65,536 keys, a lookup is ~16
    comparisons, no slower in practice than hashing a `u16`. Iteration is
    sorted, so output is deterministic without a separate sort. Unlike a
    pre-allocated 65,536-slot array, memory grows with the clients actually
    seen.
  - **Deposits use a `HashMap`.** They may number in the millions and are only
    ever looked up by ID, never iterated.
- **Measured** with `cargo run --release --example large_file` on an Apple
  Silicon laptop:

  | Rows | File | Time | Rows/s | Peak heap |
  |---|---|---|---|---|
  | 1M | 32 MB | 0.6 s | 1.7 M | 43 MB |
  | 10M | 333 MB | 5.9 s | 1.7 M | 319 MB |
  | 50M | 1.7 GB | 32.5 s | 1.5 M | 1.26 GB |

  Worst-case scenarios at 10M rows (`large_file -- all 10000000`):

  | Scenario | File | Time | Rows/s | Peak heap |
  |---|---|---|---|---|
  | realistic | 333 MB | 6.0 s | 1.7 M | 319 MB |
  | deposits | 336 MB | 5.5 s | 1.8 M | 634 MB |
  | disputes | 291 MB | 5.9 s | 1.7 M | 319 MB |
  | hostile | 326 MB | 6.8 s | 1.5 M | 161 MB |

  - **Speed is constant per row.** Throughput doesn't degrade with file size
    or access pattern: random lookups into millions of deposits (`disputes`)
    run as fast as realistic data, because parsing the CSV takes about 80% of
    the time. Hostile input is ~12% slower, from building errors for the
    rejected and invalid rows.
  - **Memory grows with stored deposits, not file size.** About 60% of the
    rows are deposits. Each is a 24-byte entry plus a 1-byte control byte,
    but the `HashMap` doubles its capacity in steps and briefly holds both
    tables while it does, so the cost at peak is ~30–75 bytes per deposit
    depending on where the count falls in that cycle: ~42 in the realistic
    runs, ~63 when every row is a deposit. Accounts add at most a few MB.
    Withdrawals and dispute rows cost nothing once applied.
- **Concurrent streams.** `process` is generic over `Read` and `Write`, and an
  `Engine` has no global state, so a server could run one engine per TCP
  stream.

### Limits and what I'd change for production

- **Stored deposits grow without bound.** Transaction IDs span the full `u32`
  range, so in the worst case all ~4.3 billion are deposits: 2³³ map slots of
  25 bytes, about 215 GB, peaking around 320 GB while the last resize holds
  the old table too. A production system would bound this, e.g. a dispute
  window after which deposits are evicted, or an on-disk store. Cheaper
  entries would help too: storing the amount as an `i64` of ten-thousandths
  instead of a 16-byte `Decimal`, and removing deposits once resolved or
  charged back (both final).
- **Clients shared across streams.** Running one engine per stream assumes
  each client's transactions arrive on a single stream. If they don't,
  accounts need shared ownership. Sharding clients across worker tasks, each
  owning its accounts, would avoid lock contention.
- **Visibility.** Rejected transactions are counted in a one-line summary,
  and only logged individually in debug builds. In production they'd go to
  metrics and an alerting or review queue.

## Assumptions

Where the spec leaves a choice, these follow what a bank would do.

### Input

- The first line is always the header (`type, client, tx, amount`). A file
  without one has its first transaction read as the header, so it's lost and
  the rest fail as invalid rows.
- Columns are matched by header name, and leading and trailing whitespace is
  trimmed from every field.
- Fields are never quoted, so quote characters aren't special. A stray `"`
  makes only its own row invalid. With standard CSV quoting it would open a
  field that swallowed every following row, silently dropping valid
  transactions.
- The amount column may be left off entirely for disputes, resolves and
  chargebacks. Extra trailing columns are ignored.
- Transaction types are case-insensitive (`deposit`, `Deposit`, `DEPOSIT`).
- Amounts don't contain thousands separators or other grouping characters.
- Amounts with more than 4 decimal places are rounded to 4 using half-to-even
  (banker's) rounding, which avoids the upward bias of half-up rounding across
  many transactions. Output always has 4 decimal places.
- Deposits and withdrawals must have a positive amount. Zero or negative
  amounts are invalid rows.
- Invalid rows (unknown type, bad or missing amount, missing client or tx
  column, IDs out of range) are skipped and logged, and the rest of the file
  is still processed.
- An invalid row doesn't lock, or otherwise affect, the client it seems to
  name. If a row fails to parse, none of its fields can be trusted, including
  the client ID, so locking could freeze the wrong account. Locking can't be
  undone and the spec only locks on a chargeback, so a formatting error from a
  partner shouldn't freeze a client. An invalid row also doesn't create an
  account.

### Accounts

- Any row referencing an unknown client creates their account, even if the
  transaction itself is rejected, so every client in the input appears in the
  output.
- Withdrawals can only use available funds. Held funds can't be withdrawn.
- Balances can go negative. Disputing a deposit whose funds were already
  withdrawn leaves `available` negative, and a chargeback then leaves `total`
  negative: the client owes the money. This is the deposit, withdraw,
  reverse-the-deposit fraud case, and rejecting the dispute would let it
  succeed.
- A locked account is frozen for review. After a chargeback it rejects every
  later transaction, including deposits, withdrawals and disputes on its other
  deposits.
- A transaction that would push a balance or total beyond what `Decimal` can
  represent (about 7.9 × 10²⁸) is rejected.

### Disputes

- Only deposits can be disputed. A withdrawal's funds have already left the
  account, so "holding" them has no clear meaning. Disputes, resolves and
  chargebacks referencing a withdrawal are treated like an unknown transaction.
- A dispute, resolve or chargeback from a client who doesn't own the
  referenced transaction is ignored and logged. Otherwise any client could
  freeze another client's funds.
- A resolved dispute is final, and the deposit can't be disputed again. This
  stops a client repeatedly disputing the same deposit to keep funds held.
  Real card networks do allow a transaction to be presented again, so this is
  a deliberate simplification.
- Disputes, resolves and chargebacks that don't apply (unknown transaction,
  resolving or charging back an undisputed deposit, disputing twice) are
  treated as partner errors: ignored and logged.

### Transaction IDs

- Transaction IDs are trusted to be globally unique. As a cheap safeguard, a
  deposit reusing an earlier deposit's ID is rejected and logged, keeping the
  first. Other reuse (e.g. a deposit reusing a withdrawal's ID) isn't detected,
  as that would mean remembering every ID seen.
