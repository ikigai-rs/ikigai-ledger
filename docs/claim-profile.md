# Claim cost by ledger size

Run the ignored benchmark from the repository root:

```sh
cargo test --release --test claim_profile -- --ignored --nocapture
```

Each sample uses a new RocksDB store under `target/`, populated through the ledger's
append endpoint. The fixture has 100, 1,000, 5,000 or 10,000 open items and their normal
filing transitions, with no waiters, offers, or preexisting claims. The benchmark runs one
uncontended leased claim by item number under a principal-bearing worker grant. It also
times one root label, comment, and close on separate items. All four use the scoped store
door. The benchmark disables admission to the kernel read cache, uses a 30-second store
budget, and does not enable the store text index. Setup, snapshotting, and cleanup are
outside the timers. These are single samples in a local process, not tail latencies or
HTTP measurements.

The benchmark reports the elapsed time at each store endpoint called by the claim.
Set `CLAIM_PROFILE_SPARQL=1` to print the full queries and update statements. On the 100-
and 10,000-item fixtures it also captures a second claim on a fresh item, restores the
pre-claim RDF, and replays the six statements individually in order through the same
scoped update door. It verifies that replay reaches the same RDF state. The split timings
include a separate parse, footprint copy, and commit for each statement, so do not add
them to estimate the production batch. The real claim still uses one atomic update.

## Before and after the fix

The paired samples below were taken on the same x86-64 Intel i7-11800H machine, with
Rust/Cargo 1.100.1 and ikigai-store 0.7.2. The 1,000- and 5,000-item per-statement timings came from a locally modified replay.
The documented command with the committed benchmark replays individual statements only
at 100 and 10,000 items. Each cell is one elapsed sample in milliseconds. The separate
statement replays include their own setup and are not additive. The baseline 1,000-item
sample overlapped a test compilation, so its absolute times may be inflated. The
41.9 ms claim at 5,000 items after the fix was one noisy sample, not a trend.

### Before the fix

| Measurement | 1,000 items | 5,000 items | 10,000 items |
|---|---:|---:|---:|
| Claim | 42.696 | 75.384 | 154.350 |
| 1. Insert claim event | 0.595 | 0.645 | 0.656 |
| 2. Set claim fields and epoch | 0.691 | 0.700 | 0.701 |
| 3. Revise claim event | 0.283 | 0.300 | 0.302 |
| 4. Append transition | 0.804 | 1.828 | 2.959 |
| 5. Spend offer | 0.293 | 0.270 | 0.269 |
| 6. Remove place | 11.001 | 54.765 | 115.615 |

### After the fix

| Measurement | 1,000 items | 5,000 items | 10,000 items |
|---|---:|---:|---:|
| Claim | 17.215 | 41.866 | 19.320 |
| 1. Insert claim event | 0.590 | 0.659 | 0.738 |
| 2. Set claim fields and epoch | 0.677 | 0.691 | 0.730 |
| 3. Revise claim event | 0.297 | 0.322 | 0.296 |
| 4. Append transition | 0.782 | 1.809 | 2.942 |
| 5. Spend offer | 0.280 | 0.263 | 0.224 |
| 6. Remove place | 0.425 | 0.422 | 0.444 |

The old removal asked the store for every `rdf:type` quad, because the place and type
were both variables. Items and their events also have types, so the scoped store copied
more data as the ledger grew. The removal now names `ledger:WaitPlace` as the type to
delete. All six removal paths use that same narrower pattern. Other queue predicates can
still cost more when many places exist, but ordinary item growth no longer widens the type
probe.

## Why the cleanup grew before the fix

Before the fix, the final claim statement in `after_claim_ops` removed any queue place
for the item and claimant using the pattern below. The full statement also deleted the
seven other place fields, each with an analogous `OPTIONAL`.

```sparql
PREFIX ledger: <https://ikigai-rs.dev/ns/ledger#>
PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
DELETE {
  GRAPH <urn:iki:ledger:graph:default> { ?own rdf:type ?ownF0 . }
}
WHERE {
  GRAPH <urn:iki:ledger:graph:default> {
    <urn:example:item> ledger:claimedBy "profile-worker" ;
      ledger:claimedAt "2026-09-15T00:00:00Z"^^xsd:dateTime .
    ?own ledger:waitsOn <urn:example:item> ;
      ledger:waiter "profile-worker" ;
      ledger:waiterPrincipal <urn:claim-profile:worker> .
    OPTIONAL { ?own rdf:type ?ownF0 }
  }
}
```

The `waitsOn` join limited which places SPARQL could **delete**, but not which triples
the scoped door first **copied**. In ikigai-store 0.7.2, `confine::footprint` gathered
probes from the WHERE and DELETE template. In both places, `?own rdf:type ?ownF0`
had only the predicate bound. The footprint deduplicated that probe without propagating
the join's runtime bindings. The scoped door therefore read every `rdf:type` quad in
the graph from RocksDB even when `waitsOn` matched no place, copied those quads into a
scratch store, and checked and compared the scratch result before committing. Each
filing added an item type and a transition type, and typed events could grow the copy
even at a fixed item count. An empty queue was enough to show the slowdown.

“Append transition” still grew slightly in the scoped replay, from 0.78 to 2.94 ms
after the fix, but the cause was not isolated. Its variable-subject and variable-object
inserts would trigger broad predicate probes in the unscoped door's triple-term depth
check when that check runs. The scoped door used here checks only the added quads.

The claim's offer guard is in the earlier statements. A loaded queue can add other costs independently. The queue read fetches
the target item's places and filters out expiry in the ledger. An ended or missing
offer that needs settlement can add reads and a separate write before the claim. Writer
queue time and real host cache invalidation are not measured here.

## Measuring the lock interval

The benchmark's `graph-update` duration includes work outside the lock, so it is an
upper bound on lock hold, not the lock measurement. For direct timing, the investigation
used a local copy of `ikigai-store` 0.7.2 selected with Cargo's
`--config 'patch.crates-io.ikigai-store.path="target/path-to-local-copy"'`. No store
patch is required to run the benchmark.

- In `GraphUpdateEndpoint::invoke` in the store's `src/endpoints.rs`, start a monotonic
  timer immediately after `write_lock_for(deadline)` returns. Take its elapsed time
  after `text_apply`, just before dropping the guard. Emit the sample after releasing
  the guard. This excludes admission, parsing on the writer thread before lock
  acquisition, and post-commit invalidation.
- In the store's `src/confine.rs`, record `before.len()` and time `copy` and
  `update.on_store(&scratch).execute()` separately in `scoped_update`. Return the
  measurements alongside the update result so printing does not extend the lock.
  Filter the log to requests containing the benchmark holder `profile-worker` or
  starting with the benchmark's `# claim-profile split` marker. Use the first claim
  sample at each size for the lock-duration column.
