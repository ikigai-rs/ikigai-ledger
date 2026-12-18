# Choosing an exclusion mode at 50,000 open items

The median JSON request took 3.49 seconds with the full list and about 0.66 seconds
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
| text/plain | all | 645,641 | 0.693845 | 0.666319 | 0.671234 | 0.671234 |
| text/plain | count | 485 | 0.672622 | 0.668116 | 0.680579 | 0.672622 |
| text/plain | none | 394 | 0.673601 | 0.664878 | 0.662390 | 0.664878 |
| application/json | all | 9,669,229 | 3.487412 | 3.497956 | 3.460236 | 3.487412 |
| application/json | count | 1,957 | 0.658742 | 0.664817 | 0.660830 | 0.660830 |
| application/json | none | 1,870 | 0.663102 | 0.663646 | 0.661531 | 0.663102 |
| text/turtle | all | 4,262,554 | 1.359672 | 1.341642 | 1.333029 | 1.341642 |
| text/turtle | count | 3,765 | 0.677999 | 0.662081 | 0.670523 | 0.670523 |
| text/turtle | none | 2,609 | 0.664899 | 0.658646 | 0.663703 | 0.663703 |

## Why the JSON times converge

The previous single debug run took 6.77 seconds for JSON `count` and 1.83 seconds for
`none`. That gap did not recur. Here `count` was 2.272 milliseconds faster at the median,
but the order reversed in round two. The difference is smaller than the spread of the
three `count` runs. These samples do not establish a speed advantage for either mode
or identify the cause of the earlier outlier.

Both compact paths read the same slim readiness records and complete only ranked items.
`count` also tallies reasons in a small map and serializes it. JSON `all` loads and
decorates full excluded items. Plain `all` already uses slim records, so its large
reduction in answer size buys little time in this fixture. Every mode still checks
readiness across the open ledger.
