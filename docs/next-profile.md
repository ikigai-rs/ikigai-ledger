# `next` exclusion modes at 50,000 open items

Measured with `cargo test --test next_benchmark measure_exclusion_faces_50000_open -- --ignored --nocapture` on 2026-12-17, Linux x86_64, Intel Core i7-11800H, rustc 1.100.1 and Cargo 1.100.1. This is a debug build, in-memory durable store, with one cold endpoint request for each face and value in the order below; store-level caches and operating-system caches can be warm from preceding requests. Times include selection and rendering, not fixture creation. These are single observations, not a latency distribution.

The fixture in `tests/next_benchmark.rs` inserts 66,666 items of which 50,000 are open, with regular claims, deferrals, blocks, labels, cross-ledger links and mirrors. The default limit of three ranked items applies. The clock advances between calls. The fixture's number and mix of exclusions determine the output sizes.

| Face | excluded | Answer bytes | Elapsed |
|---|---|---:|---:|
| plain | all | 645,641 | 7.566193984 s |
| plain | count | 485 | 1.834471494 s |
| plain | none | 394 | 1.833652223 s |
| JSON | all | 9,669,229 | 39.887961347 s |
| JSON | count | 1,957 | 6.769301553 s |
| JSON | none | 1,870 | 1.833633116 s |
| Turtle | all | 4,262,554 | 4.99047979 s |
| Turtle | count | 3,593 | 1.830638438 s |
| Turtle | none | 2,609 | 1.825906207 s |

Raw output: `face=text/plain excluded=all elapsed=7.566193984s result=645641 bytes`; `face=text/plain excluded=count elapsed=1.834471494s result=485 bytes`; `face=text/plain excluded=none elapsed=1.833652223s result=394 bytes`; `face=application/json excluded=all elapsed=39.887961347s result=9669229 bytes`; `face=application/json excluded=count elapsed=6.769301553s result=1957 bytes`; `face=application/json excluded=none elapsed=1.833633116s result=1870 bytes`; `face=text/turtle excluded=all elapsed=4.99047979s result=4262554 bytes`; `face=text/turtle excluded=count elapsed=1.830638438s result=3593 bytes`; `face=text/turtle excluded=none elapsed=1.825906207s result=2609 bytes`.
