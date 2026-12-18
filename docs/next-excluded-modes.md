# Choosing an exclusion mode at 50,000 open items

The median JSON request took 3.36 seconds with the full list and about 0.67 seconds
with either compact mode. The answer shrank from 9,669,229 bytes to 1,957 bytes with
reason counts or 1,870 bytes with only the ranking and its metadata.

## Method

Run the ignored benchmark from the repository root.

```sh
cargo test --release --test next_benchmark measure_exclusion_faces_50000_open -- --ignored --nocapture
```

Measured on December 17, 2026 (Pacific time) on an Apple M5 Pro running macOS 27.2.1
arm64 with Cargo and rustc 1.100.1. Each of the 27 requests starts with a fresh kernel,
in-memory store, endpoint cache and ticking test clock. For each new round the benchmark
moves the first face and the first mode to the end of their respective lists. The table
shows the first round's order. Each cell had the same byte length in all three rounds.

The `bulk` fixture in `tests/next_benchmark.rs` inserts 66,666 items, closing every fourth
item and leaving 50,000 open. It includes claims, deferrals, labels, blocks, cross-ledger
links and mirrors. Each request uses the default policy and limit of three. Timing starts
after loading the fixture and covers one local `next` request through conversion of the
answer to a UTF-8 string. It includes readiness, ranking and rendering. It excludes
fixture setup, teardown and network transport.

## Raw times and medians

All times are seconds. Answer size is in bytes.

| Face | excluded | Bytes | Run 1 | Run 2 | Run 3 | Median |
|---|---|---:|---:|---:|---:|---:|
| text/plain | all | 645,641 | 0.885642 | 0.674228 | 0.685534 | 0.685534 |
| text/plain | count | 485 | 0.795075 | 0.677998 | 0.680370 | 0.680370 |
| text/plain | none | 394 | 0.713986 | 0.670119 | 0.681717 | 0.681717 |
| application/json | all | 9,669,229 | 3.362771 | 3.350501 | 3.477755 | 3.362771 |
| application/json | count | 1,957 | 0.665721 | 0.672895 | 0.670885 | 0.670885 |
| application/json | none | 1,870 | 0.666765 | 0.671818 | 0.682985 | 0.671818 |
| text/turtle | all | 4,262,554 | 1.300774 | 1.310315 | 1.311526 | 1.310315 |
| text/turtle | count | 3,765 | 0.675526 | 0.667169 | 0.672226 | 0.672226 |
| text/turtle | none | 2,609 | 0.666729 | 0.670213 | 0.668716 | 0.668716 |

## Why the JSON times converge

The previous single debug run took 6.77 seconds for JSON `count` and 1.83 seconds for
`none`. That gap did not recur. Here `count` was 0.933 milliseconds faster at the median,
but the order reversed in round two. The difference is smaller than the spread of the
three `count` runs. These samples do not establish a speed advantage for either mode
or identify the cause of the earlier outlier.

Both compact paths read the same slim readiness records and complete only ranked items.
`count` also tallies reasons in a small map and serializes it. JSON `all` loads and
decorates full excluded items. Plain `all` already uses slim records, so its large
reduction in answer size buys little time in this fixture. Every mode still checks
readiness across the open ledger.
