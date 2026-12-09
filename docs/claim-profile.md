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
Rust/Cargo 1.100.1 and ikigai-store 0.7.2. Both use the command above. For these two
runs only, the local benchmark was set to replay the six statements at every size; the
committed benchmark remains unchanged. Each cell is one elapsed sample in milliseconds.
The separate statement replays include their own setup and are not additive. The baseline
1,000-item sample overlapped a test compilation, so its absolute times may be inflated.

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

## Why the cleanup grows

The final claim statement in `after_claim_ops` removes any queue place for this item
and claimant. Its SPARQL below shows the costly part. The full statement also deletes
the seven other place fields, each with an analogous `OPTIONAL`.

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

The `waitsOn` join limits which places SPARQL can **delete**, but not which triples
the scoped door first **copies**. In `ikigai-store` 0.7.2, `confine::footprint` gathers
probes from each statement's WHERE and DELETE template. In both places,
`?own rdf:type ?ownF0` has only the predicate bound. The footprint deduplicates
that probe but does not propagate the join's runtime bindings to it. The copy therefore
reads every `rdf:type` quad in the ledger graph from RocksDB, even when `waitsOn`
matches no place. The store inserts those quads into an in-memory scratch store and
then checks and diffs the scratch result before committing. In this fixture each append
adds an item type and a filing transition type. In a busy ledger, typed events and other
typed records can grow the copy even at a fixed item count. The other cleanup probes can
also copy queue-field quads from unrelated items if those predicates are populated.

The claim's offer guard is in the earlier statements. An empty queue already shows
the slowdown. A loaded queue can add other costs independently. The queue read fetches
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
