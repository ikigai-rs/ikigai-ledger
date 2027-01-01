# Listing unmet close conditions

Ledger #4846 follows [the close-condition design](close-condition.md). On
`d1d7c63`, asking for `items condition=unmet` on one item without a declaration
returned that item. The argument did not narrow the listing.

## Measurement

On January 1, 2027 I timed the full endpoints in a release build on an Apple M5 Pro
(18 logical CPUs, 64 GiB, macOS 27.3.1, rustc 1.100.1, ikigai-store 0.7.4,
Oxigraph 0.5.14). The machine was shared. The one-minute load average was
12.85 at the start and 3.23 at the end. One reader ran without concurrent
writes to its store.

The [listing profile](../../tests/listing_profile.rs) uses a separate RocksDB
directory per size. It copies a 200-item seed using the scale round's loader,
shifting item numbers and IDs and repeating titles and timestamps. Each item is
open, with a body, two comments, two initial labels and two label edits. Each
except the first in its group links to its predecessor as related. At each size
I declared conditions on the first 10, then 90 more. Each lacks both a required
child and an owner's acknowledgment. The host registered no evidence kinds.

For the trial I inserted the candidate subquery into the generated page and count
queries in a local build. Each cell is **cold / warm in milliseconds**, medians of five. Cold means the
first read on each reopened store, excluding open time and retaining the OS file
cache. Warm means five reads on one handle after a warm-up. The kernel admits no
cached answers. Both requests use `status=all` and JSON. The page uses the default
sort, `limit=1 omit=body,comments,attribution`, and includes the usual unreadable
item probe. Every read checks the total and every page checks the row count.

| Items | Declared | Page | Page unmet | Count | Count unmet |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 0 | 50.163 / 48.820 | 9.136 / 8.484 | 4.787 / 4.143 | 0.084 / 0.059 |
| 1,000 | 10 | 53.229 / 52.064 | 78.483 / 78.599 | 5.492 / 4.656 | 1.510 / 1.247 |
| 1,000 | 100 | 66.296 / 64.422 | 89.376 / 88.293 | 7.324 / 6.561 | 4.714 / 4.176 |
| 10,000 | 0 | 425.481 / 408.839 | 86.212 / 81.278 | 46.191 / 40.690 | 0.102 / 0.064 |
| 10,000 | 10 | 456.177 / 448.643 | 293.082 / 284.782 | 53.437 / 46.395 | 1.391 / 1.218 |
| 10,000 | 100 | 569.333 / 561.470 | 335.234 / 326.792 | 67.460 / 61.149 | 4.711 / 4.043 |
| 20,000 | 0 | 893.595 / 884.157 | 170.484 / 171.892 | 91.841 / 92.423 | 0.106 / 0.063 |
| 20,000 | 10 | 953.287 / 960.140 | 534.269 / 536.497 | 101.756 / 103.316 | 1.465 / 1.238 |
| 20,000 | 100 | 1189.147 / 1188.360 | 620.398 / 618.522 | 135.099 / 134.909 | 4.755 / 4.108 |

## Decision

Build the opt-in filter. The gate is zero additional store work on ordinary reads
and no increase over an ordinary page or count when explicitly filtering a
ledger without close conditions. Omitting the argument leaves the queries
unchanged. Asking for it costs one graph-scoped `ASK` for a `closeWhen` edge
**in place of** the normal selection when there is none. The empty count took
at most 0.106 ms cold. The remaining page cost includes the existing corpus
probe, which still grows with ledger size. A pilot guarding only the missing
pattern inside the query cost 87.6 ms cold versus 52.8 ms unfiltered on 1,000
individually filed items with no declarations.

With a declaration present, the probe supplies no IDs. The measured candidate
joins distinct item IDs from the bulk close check to the listing patterns with
`LATERAL`, before ordering and paging. The count and page use the same snapshot,
so a write after a positive probe cannot make their membership disagree.
A negative probe itself determines both. Both waiting and stuck items match.
Status and the other filters still apply. Ready and revisit conditions do not count.

At 1,000 items with declarations the filtered page cost an extra 23–25 ms cold.
At both larger sizes it was faster. Filtered counts stayed under 5 ms across
these shapes. Keep using the store's predicate index. A separate maintained
index would have to track links, labels, closes, reopens, mirrors, acknowledgments,
withdrawals and host evidence rules. Measure again before extrapolating to
dense conditions or large party sets.

## Implementation check

I repeated the matrix on fresh stores with the implemented endpoints on the same
machine (one-minute load 2.16 to 1.62). All totals and page sizes agreed.
With zero declarations the filtered cold / warm pages took 9.3 / 8.4, 87.7 / 81.3
and 171.8 / 173.9 ms in increasing size order, versus 50.9 / 48.9, 427.2 / 415.1
and 905.9 / 897.7 ms unfiltered. The empty count took up to 0.149 ms cold.
At 20,000 items with 100 declarations the filtered page took 618.9 / 622.3 ms
and the filtered count took 4.736 / 4.069 ms.

To repeat with a fresh directory, run
`PROFILE_DIR="$(mktemp -d)" cargo test --release --test listing_profile unmet_condition_profile -- --ignored --nocapture`.
