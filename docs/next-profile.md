# `next` cost by ledger size

Run the ignored benchmark from the repository root (it is not part of the default run):

```sh
cargo test --release --test next_profile -- --ignored --nocapture --test-threads=1
```

`NEXT_PROFILE_SIZES=1000,5000` picks other sizes and `NEXT_PROFILE_SHAPE_SIZE=50000` the
size of the shape and ablation runs. Three tests: `next_by_size`, `next_by_shape` and
`readiness_select_ablation`.

Each sample is a new RocksDB store under `target/` with the production 15 s store budget,
filled through `graph-update` with a queue-shaped ledger: 95% of items open, 40% of the
open ones claimed by one of 40 workers on a lease (a quarter of the leases already
expired), 5% deferred, 10% blocking the next item, labels `rust` (a third) and `ops` (a
seventh). A graph write before a call makes it **cold** (the store's cache is invalidated);
the call repeated with no write between is **warm** and is served from the kernel cache.
Every scoped SELECT is timed at the store endpoint. "Rest" is the remainder of the call:
decoding the rows, the `blocks` graph and cycle check, leverage, readiness, ranking and
rendering, all in Rust. These are single local samples (macOS, Rust 1.100.1, ikigai-store
0.7.2, oxigraph 0.5.14), unloaded and with no concurrent writer, not tail latencies or HTTP
timings. The fixture has no bodies or comments (see "What I could not determine").

## 1. The size table

| open items | call | cold ms | store SELECTs ms | rest (Rust) ms | warm ms |
|---:|---|---:|---:|---:|---:|
| 1,000 | plain, no query | 26 | 23 | 3 | 0 |
| 1,000 | json | 42 | 38 | 4 | 0 |
| 1,000 | json omit=body,comments,attribution | 40 | 37 | 4 | 0 |
| 1,000 | json comments=none | 40 | 37 | 4 | 0 |
| 5,000 | plain, no query | 116 | 102 | 14 | 0 |
| 5,000 | json | 206 | 187 | 19 | 0 |
| 5,000 | json omit=body,comments,attribution | 191 | 173 | 18 | 1 |
| 5,000 | json comments=none | 189 | 171 | 18 | 1 |
| 20,000 | plain, no query | 496 | 434 | 62 | 0 |
| 20,000 | json | 859 | 780 | 79 | 2 |
| 20,000 | json omit=body,comments,attribution | 835 | 758 | 78 | 2 |
| 20,000 | json comments=none | 836 | 757 | 79 | 2 |
| 50,000 | plain, no query | 1,320 | 1,154 | 166 | 0 |
| 50,000 | json | 3,925 | 3,710 | 215 | 4 |
| 50,000 | json omit=body,comments,attribution | 3,848 | 3,645 | 203 | 4 |
| 50,000 | json comments=none | 3,842 | 3,636 | 205 | 4 |

(The benchmark also prints `omit=… comments=none` and `labels=rust` rows; they match the
rows above.) **Not reproduced as reported:** the cold cost is linear, about 26 µs per open
item on the plain face (1.3 s at 50,000), not seconds at 5,000 and not 15 s anywhere. The
warm call is a cache hit and costs nothing.

`omit=` and `comments=` do not make `next` cheaper. The JSON face reads every open item
whole (`select::ready_full_at`) before it knows what the answer shows, whatever the shape,
so the shape only changes what is rendered. At 50,000 items the JSON face is 3x the plain
face, and it is the same with or without the options.

## 2. What grows

Every step at 50,000 open items, `plain` face, cold (`limit=1`; one run):

| Step | ms | Share | Scales with |
|---|---:|---:|---|
| readiness SELECT (`load_open_for_readiness`) | 955 | 74% | open items |
| standing-offer SELECT (`wait::standing_offers`) | 96 | 7% | open items |
| scan `ledger:label`, `ledger:blocks`, `ledger:about` (`fill_by_scan`) | 48 + 17 + 0 | 5% | triples of that predicate |
| `complete` of the ranked items | 14 | 1% | the ranked items only |
| mirror SELECT, two `?p ?o` and child queries | 0 | 0% | |
| Rust: decoding, `blocks` graph, cycle check, leverage, readiness, ranking, rendering | 161 | 12% | open items |

The same split at 5,000 and 20,000 items is within a few points of this, so one step is the
cost and it scales linearly. The `blocks` graph, the cycle check and leverage are cheap:
even a chain through all 20,000 items (the worst case for leverage) adds 50 ms.

**The readiness SELECT**, from `src/model.rs` (`load_open_for_readiness`):

```sparql
SELECT ?item ?kind ?number ?title ?status ?priority ?deferred ?holder ?created ?modified
       ?state ?expires ?awaiting
WHERE { GRAPH <graph> {
  { SELECT ?item ?number ?title ?status WHERE {
      ?item a ledger:Item ; ledger:number ?number ; dcterms:title ?title ; ledger:status ?status .
      FILTER EXISTS { ?item ledger:status ledger:open } } }
  OPTIONAL { ?item dcterms:created ?created }   OPTIONAL { ?item dcterms:modified ?modified }
  OPTIONAL { ?item a ?kind . FILTER(?kind != ledger:Item) }
  OPTIONAL { ?item ledger:priority ?priority }  OPTIONAL { ?item ledger:deferred ?deferred }
  OPTIONAL { ?item ledger:claimedBy ?holder }   OPTIONAL { ?item ledger:state ?state }
  OPTIONAL { ?item ledger:leaseExpires ?expires } OPTIONAL { ?item ledger:awaiting ?awaiting }
} } ORDER BY DESC(COALESCE(xsd:dateTime(?modified), xsd:dateTime(?created))) DESC(?number)
```

The store is oxigraph's evaluator (spareval). It has no query planner that picks a join
order from the data; it evaluates the pattern as written. The inner SELECT is a four-triple
join over every item with a `FILTER EXISTS` probe per row. Each of the nine OPTIONALs is
then a left join of 20,000+ rows against that predicate's triples, and the ORDER BY sorts
all rows. Removing one part at a time (`readiness_select_ablation`, indicative, not
additive):

| Variant | 20,000 items ms | 50,000 items ms |
|---|---:|---:|
| as sent | 351 | 912 |
| no ORDER BY | 333 | 861 |
| no claim/state OPTIONALs (5) | 259 | 681 |
| no timestamp OPTIONALs (2) | 276 | 725 |
| no kind OPTIONAL | 328 | 854 |
| inner SELECT only | 139 | 355 |

Forty percent of the query is the inner four-triple join, and the rest is spread evenly
over the OPTIONALs; no single join, and not the sort, carries it. That is why 0.27.4's
work on one join (PR 169) helped under CPU contention but could not change the slope.

## 3. The jump

At a fixed 20,000 open items, cold, the shapes the item names:

| Shape | cold ms | store ms | rest ms |
|---|---:|---:|---:|
| typical (40% claimed, 10% blocks) | 504 | 435 | 68 |
| nothing claimed | 494 | 429 | 65 |
| 90% claimed | 514 | 455 | 59 |
| 90% claimed, all leases expired | 514 | 456 | 58 |
| no `blocks` edges | 479 | 419 | 60 |
| half the items block another | 515 | 447 | 68 |
| one chain through every item | 552 | 477 | 75 |
| no labels | 469 | 413 | 56 |
| bare: no claims, deferrals, blocks or labels | 449 | 394 | 55 |

**No ledger shape moves the cold cost from tens of milliseconds to seconds.** Claimed share,
lease expiry, `blocks` edges and labels change it by under 25%; the cost is the number of
open items. A label filter (`labels=rust`) is slightly dearer, not cheaper, because it adds a
query and the whole ledger is still read first, which `tests/next_whole_ledger.rs` requires.

A plausible cause for 12-16 that the code does support is **the cache hit rate, not the
cold cost.** A warm `next` is free and a cold one costs the table above, so the daily median
is the median of a mixture: while writes are rare most calls hit the cache and the median is
tens of milliseconds, and when writes arrive often enough that most calls follow one, the median
becomes the cold cost. A median that went from 80 ms to 1.9 s with the same release and request
fits a rise in the write rate (more claims, comments and closes per second) without any slowdown
of `next`. The report also fits an open set larger than 50,000: at 113,200 open items an earlier
read took 48 s (the comment on `load_open_for_readiness`), and cost is linear per call
here, so roughly 3 s plain at 113,000 before CPU contention. `tests/next_benchmark.rs`'s loaded runs
show contention multiplies the SELECT's time; a hub serving other work on the same cores
would stretch a 1-3 s cold call toward the 15 s budget, which would explain the ~100 refusals a day
on the same 0.27.2 tail.

### What I could not determine

- The operator's open-item count. If it is under 50,000, nothing here reaches 15 s without
  load, and the missing factor is contention or something this fixture lacks.
- The write rate and its change on 12-16, which the access log has and I do not.
- Whether the ledger has bodies and comments in the volumes that matter for the JSON face
  (this fixture has none; the JSON face reads and renders every open item whole, so it is
  dearer than measured here, not cheaper).
- Concurrent writers and CPU contention: the run is unloaded.
- Several leases churning (a claim renews its lease by writing); each is a write that makes
  the next call cold, and that write rate is the thing to read from the log.

## 4. The narrow fix: none

I found no single query or pattern that can be bound tighter without changing what `next`
decides. The ORDER BY is not the cost (5%). Dropping the five claim OPTIONALs would save 25%
but they are what readiness reads. The inner `FILTER EXISTS` exists so that a subject with
several status values stays listed (see the comment in `load_open_for_readiness`) and the
store's row order decides which value supplies a single-valued field; changing either
changes decisions. The offers query (7%) reads every open item to find the
few with an offer, and a rewrite would save at most that. So the PR carries the benchmark
and this diagnosis, and no fix.

## Choices for the hub

`docs/design/ordered-listing.md` does not exist on main, so none of these is placed against
it; the ordered-listing projection would be the natural home for the first two.

| Option | Costs | Makes cheap | `next_whole_ledger.rs` risk |
|---|---|---|---|
| A maintained readiness projection (per-item claimed, deferred, awaiting, blocked-by counts, kept up to date by each write) | A new persisted shape, a migration, every write path touching it; a write that forgets it makes `next` wrong | The cold call: reading the ready rows only, close to one item read | Reintroduces both: a projection built from a filtered or bounded set repeats the invisible-blocker and the 500-row defects, so it must cover the whole ledger |
| An incremental `blocks` graph and leverage | State held in memory per ledger, rebuilt on restart, invalidated by every `blocks` write | Rust remainder (12%) only; the SELECT is the cost | Same; and the cycle refusal must still run on every change |
| A cached ready set keyed on fewer writes (a thread per ledger, or ignoring comment and label writes) | Needs the store to say which writes touch readiness; a missed dependency serves a stale answer | Calls after writes that do not change readiness (comments, edits) | Does not risk the whole-ledger rule; a wrong dependency makes a stale ready set, which hands out claimed work |
| A cheaper readiness read: replace the 9 OPTIONALs with one scan per predicate in Rust (as `fill_by_scan` already does for labels) | Rewrites row-order tie-breaking for hand-edited multi-valued items; needs the differential test in `next_benchmark.rs` | Perhaps 2-3x on the store half (the scans cost 5% for three predicates) | None, if it still reads every open item; not measured here |
| JSON face from slim records, completing only the ranked and shown items | The JSON face renders every excluded item whole today; that is its contract | 3x on the JSON face at 50,000 | None |
| Change in ikigai-store (a join planner or predicate-bound index joins) | Outside this repository | All of the above, and `items`, whose cost is the same shape | None |

My recommendation is to read the operator's write rate and open-item count first (see above),
then the cheaper-read option, which needs no new persisted state.
