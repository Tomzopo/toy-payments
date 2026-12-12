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
- A locked (frozen) account is disabled for review: after a chargeback it rejects every later transaction, including deposits, withdrawals and disputes on its other transactions
- Only deposits can be disputed. A withdrawal's funds have already left the account, so "holding" them has no clear meaning. Disputes, resolves and chargebacks referencing a withdrawal are ignored like any unknown tx
- Balances can go negative. Disputing a deposit whose funds were already withdrawn leaves `available` negative, and a chargeback then leaves `total` negative: the client owes the money. This is the deposit, withdraw, reverse-the-deposit fraud case, and rejecting the dispute would let it succeed
- A dispute, resolve or chargeback whose client doesn't own the referenced transaction is ignored and logged. Otherwise any client could freeze another client's funds
- Transaction IDs are trusted to be globally unique, as the spec guarantees. As a cheap safeguard, a deposit reusing the ID of an earlier deposit is rejected and logged, keeping the first. Other reuse (e.g. a deposit reusing a withdrawal's ID) isn't detected, since that would need memory for every ID seen
- Any row referencing an unknown client creates their account, even if the transaction itself is rejected or ignored, so every client in the input appears in the output
- A transaction that would push a balance beyond what can be represented (about 7.9 × 10²⁸) is rejected rather than crashing the run
- Rejected transactions (insufficient funds, locked account, unknown tx, invalid dispute step) are skipped and logged with the reason when `--verbose` is enabled
- A transaction whose dispute has been resolved can't be disputed again. Resolution is final, which stops a client repeatedly disputing the same deposit to keep funds held. Real card networks allow a transaction to be presented again, so this is a deliberate simplification
