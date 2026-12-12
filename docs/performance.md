# Performance

How fast the engine runs, how much memory it uses, and why stored deposits
are kept in a `BTreeMap`. The [README](../README.md#efficiency) has the summary.

## Running the measurements

`examples/large_file.rs` measures speed and exact peak heap on large files
(stable Rust):

```sh
cargo run --release --example large_file                    # 1M and 10M rows
cargo run --release --example large_file -- 50000000        # any row counts
cargo run --release --example large_file -- input.csv       # an existing file
cargo run --release --example large_file -- all 10000000    # every scenario
cargo run --release --example large_file -- deposits 50000000         # one scenario
cargo run --release --example large_file -- scrambled all 10000000    # random tx IDs
```

Row counts generate a seeded CSV in the temp directory (deleted afterwards).
Each file is processed once from disk, and peak heap is measured exactly by a
counting allocator. A scenario name applies to the counts after it:

| Scenario | Rows | Worst case for |
|---|---|---|
| `realistic` (default) | mostly deposits and withdrawals, some disputes and resolves, rare chargebacks | – |
| `deposits` | every row a deposit with a new tx ID, over every client | memory: every row is stored |
| `disputes` | half deposits, then disputes and resolves of random earlier deposits | lookups: random access into a large map |
| `hostile` | every partner error and invalid-row kind, mixed-case types, padded fields, amounts up to 10²⁵ (past the balance limit) | correctness, and the rejection paths |

Transaction IDs ascend by default. `scrambled` gives the counts after it IDs
in pseudo-random order instead, which the spec allows and which is harder on
the deposit map.

Per-stage timings (parse, engine, full pipeline) use the built-in benchmark
harness, which needs nightly:

```sh
cargo +nightly bench            # all stages at 1k, 100k and 1M rows
cargo +nightly bench engine     # filter by name, e.g. a stage or rows_1m
```

## Results

Measured with `cargo run --release --example large_file` on an Apple
Silicon laptop:

| Rows | File | Time | Rows/s | Peak heap |
|---|---|---|---|---|
| 1M | 32 MB | 0.6 s | 1.8 M | 33 MB |
| 10M | 333 MB | 5.8 s | 1.7 M | 295 MB |
| 50M | 1.7 GB | 30.5 s | 1.6 M | 1.42 GB |

Worst-case scenarios at 10M rows, with ascending and random
(`scrambled`) transaction IDs:

| Scenario | File | Time | Rows/s | Peak heap | Random IDs: time | Rows/s | Peak heap |
|---|---|---|---|---|---|---|---|
| realistic | 333 MB | 5.8 s | 1.7 M | 295 MB | 8.2 s | 1.2 M | 235 MB |
| deposits | 336 MB | 4.4 s | 2.3 M | 494 MB | 6.6 s | 1.5 M | 378 MB |
| disputes | 291 MB | 6.6 s | 1.5 M | 249 MB | 7.6 s | 1.3 M | 203 MB |
| hostile | 325 MB | 7.5 s | 1.3 M | 149 MB | 8.1 s | 1.2 M | 119 MB |

Timings vary by about ±10% between runs on a laptop; peak heap is exact
and repeatable.

- **Speed is constant per row.** Throughput doesn't degrade with file size.
  Most of the time goes on parsing the CSV, then on deposit lookups,
  which cost more with random IDs. Hostile input is a little slower again,
  from building errors for the rejected and invalid rows.
- **Memory grows with stored deposits, not file size.** About 60% of the
  rows are deposits, at ~38 bytes each with random IDs and ~49 with
  ascending ones (a 24-byte key and value in B-tree nodes that are partly
  full; see [below](#deposits-btreemap-over-hashmap)). Accounts add at most
  a few MB. Withdrawals
  and dispute rows cost nothing once applied.

## Deposits: `BTreeMap` over `HashMap`

Deposits are only looked up by ID, so a `HashMap` is the usual choice, and
it's faster. But deposits are the one thing that grows with the input, up to
~4.3 billion `u32` IDs, so this chooses memory over throughput. Measured at
10M rows (`large_file -- all 10000000` and `-- scrambled all 10000000`, with
each map, in one session):

| Scenario | IDs | `HashMap` time | `BTreeMap` time | `HashMap` peak | `BTreeMap` peak |
|---|---|---|---|---|---|
| realistic | random | **6.2 s** | 7.2 s | 319 MB | **235 MB** |
| deposits | random | **6.1 s** | 6.2 s | 634 MB | **378 MB** |
| disputes | random | **5.7 s** | 7.6 s | 319 MB | **203 MB** |
| realistic | ascending | **5.6 s** | 5.8 s | 319 MB | **295 MB** |
| deposits | ascending | 5.2 s | **4.4 s** | 634 MB | **494 MB** |
| disputes | ascending | **5.6 s** | 6.7 s | 319 MB | **249 MB** |

With IDs in random order, which the spec allows, the `BTreeMap` uses
26–40% less memory and is 0–34% slower. The memory gap comes from how
each grows: a `HashMap` doubles its table and briefly holds both, so its
cost per deposit swings between ~30 and ~75 bytes depending on where the
count falls. A `BTreeMap` adds a node at a time, at a steady
~38 bytes per deposit with random IDs and ~49 with ascending ones (nodes
fill about two-thirds and half respectively). That steadiness can lose:
at 50M ascending rows the `HashMap` had just avoided a resize and peaked
at 1.26 GB, against 1.42 GB. Ascending IDs also flatter the `BTreeMap`'s
speed, since every insert lands in the last node. Throughput stays above
1.2M rows/s either way.

**Predictable peak memory is the deciding point when running under a
memory limit**, e.g. in a container. A limit is enforced against peak
usage: the process is killed the moment it crosses, even briefly. A
`HashMap` can sit well under the limit and then cross it during one
resize, at a point that depends on the exact deposit count, so it needs
about twice its steady usage as headroom. A `BTreeMap` has no resize
spike: its peak is its current size, about 38–49 bytes per stored
deposit, so the memory a run needs can be sized from the number of
deposits it will store. Leave 20–30% above that for allocator overhead,
since a container limit counts the process's resident memory, not just
the heap bytes measured here. Neither map bounds memory on its own; see
[Limits](../README.md#limits-and-what-id-change-for-production).
