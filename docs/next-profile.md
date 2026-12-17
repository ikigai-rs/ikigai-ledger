# `next` exclusion modes at 50,000 open items

Measured with `cargo test --test next_benchmark measure_exclusion_faces_50000_open -- --ignored --nocapture` on 2026-12-17, Linux x86_64, Intel Core i7-11800H, rustc 1.100.1 and Cargo 1.100.1. This is a debug build, in-memory durable store, with one cold endpoint request for each face and value in the order below; store-level caches and operating-system caches can be warm from preceding requests. Times include selection and rendering, not fixture creation. These are single observations, not a latency distribution.

The fixture in `tests/next_benchmark.rs` inserts 66,666 items of which 50,000 are open, with regular claims, deferrals, blocks, labels, cross-ledger links and mirrors. The default limit of three ranked items applies. The clock advances between calls. The fixture's number and mix of exclusions determine the output sizes.

| Face | excluded | Answer bytes | Elapsed |
|---|---|---:|---:|
| plain | all | 645,641 | 8.174918174 s |
| plain | count | 485 | 1.885156921 s |
| plain | none | 394 | 1.901160322 s |
| JSON | all | 9,669,229 | 39.806595021 s |
| JSON | count | 1,957 | 6.920138163 s |
| JSON | none | 1,870 | 1.943147968 s |
| Turtle | all | 4,262,554 | 5.690637477 s |
| Turtle | count | 3,593 | 2.945765922 s |
| Turtle | none | 2,609 | 1.959964369 s |

Raw output: `face=text/plain excluded=all elapsed=8.174918174s result=645641 bytes`; `face=text/plain excluded=count elapsed=1.885156921s result=485 bytes`; `face=text/plain excluded=none elapsed=1.901160322s result=394 bytes`; `face=application/json excluded=all elapsed=39.806595021s result=9669229 bytes`; `face=application/json excluded=count elapsed=6.920138163s result=1957 bytes`; `face=application/json excluded=none elapsed=1.943147968s result=1870 bytes`; `face=text/turtle excluded=all elapsed=5.690637477s result=4262554 bytes`; `face=text/turtle excluded=count elapsed=2.945765922s result=3593 bytes`; `face=text/turtle excluded=none elapsed=1.959964369s result=2609 bytes`.
