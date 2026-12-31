# `next` cost by queue size

Ledger #5009. An operator reported that `next` with no query string, on their largest queue
ledger under 0.27.6, was slow and getting slower. The daily median was 75 to 85 ms from
12-12 to 12-15 and 1,874 ms on 12-16. The p90 was 8.8 s, and about a hundred calls a day ran
out the store's 15 s budget. This is the hub's measurement of the same request on a
synthetic queue.

## In plain words

- **Reproduced.** A cold `next` costs about 0.1 ms per open item, and it also grows with
  the ledger's closed history. It is about 60 ms at 1,000 open items, 1.5 s at 20,000 and
  5 s at 50,000. The JSON face costs three times as much as the plain face. At 50,000 open
  items the JSON face takes 14.9 to 15.3 s, which is the operator's 15 s budget.
  `omit=body,comments,attribution comments=none` saves about a tenth of that. A warm
  `next`, the cached answer, is under 5 ms at every size.
- **What grows** is the readiness SELECT. It reads 13 fields of every open item, and it
  is about two thirds of the call. Next come the scan of every `label` in the graph (13%)
  and decoding the store's answer in the ledger (6 to 8%). The standing-offers query was
  9% at 50,000 open items while matching nothing. It is fixed here. The blocks graph,
  cycle check, leverage, ranking and rendering together are about 3%.
- **The jump** at a fixed size is most likely the cache, not the query. `next` is cached
  until the next write. ikigai-core does not keep an answer when a write lands while the
  answer is being computed, and it does not merge concurrent computations of one answer.
  So once a cold `next` takes longer than the gap between two writes, almost no call is
  served from the cache, and the median jumps from the cached cost to the cold cost. At
  5,000 open items, a write every 500 ms gives a median of 0 ms; a write every 100 ms
  gives 346 ms, and not one call in 20 s was served from the cache.
- **The narrow fix** is the standing-offers query. It is bound tighter, with the same
  answer, and goes from 0.46 s to under 1 ms at 50,000 open items. A second change, which
  starts the readiness read from the open items, saves a fifth of that read on a ledger
  with a long closed history. It was dropped, because it changes which value `next` uses
  for an item that holds two priorities (step 4). Everything else that would make `next`
  cheap is a change in what `next` reads or caches. The options are listed in the pull
  request for the hub.

## Running it

```sh
cargo test --release --test next_profile -- --ignored --nocapture --test-threads=1
```

The benchmark is `tests/next_profile.rs`. Its five benchmark tests are `#[ignore]`, so
they are not part of the default run:

- `next_by_size`: the size table.
- `next_steps`: the step table, at the largest size.
- `next_query_variants`: each query this pull request changes, in both its forms, straight
  at the store. It asserts that the two forms of the offers query return the same rows.
- `next_by_shape`: one size, with one property of the ledger varied at a time.
- `next_under_writes`: four readers calling `next` while one thread writes at a steady rate.

One test in the file is not ignored and runs in the default `cargo test`, so CI runs it:
`offers_query_forms_agree` (see step 4).

Environment variables narrow a run: `NEXT_PROFILE_SIZES=1000,5000`,
`NEXT_PROFILE_SHAPE_SIZE=20000`, `NEXT_PROFILE_SHAPES=queue,closed`,
`NEXT_PROFILE_CLOSED=4` (for the variants), and `NEXT_PROFILE_WRITE_MS=200`.
`NEXT_PROFILE_SPARQL=1` prints each query's text.

### The fixture

The fixture is a queue ledger, written straight into a new RocksDB store with
`INSERT DATA`, in the shapes the ledger's own writes leave. The shapes were checked against
a ledger filed, claimed, commented and closed through the endpoints. "N open items" means
N open items plus, by default, N closed ones. Every item has:

- a body, a priority, two labels (`queue` and one of `gpu`, `cpu` or `io`) and one comment;
- a filing transition.

Of the open items:

- 30% are claimed by one of 64 workers on a 30-minute lease. A tenth of those leases have
  run out. A tenth of the claimed items have a live waiter queued on them.
- 5% of the unclaimed items are deferred.
- 5% block the next item.

Each closed item also has a claim event, a release event, a status event and three more
transitions. Nothing is offered, and there are no cross-ledger links.

### What the numbers are

- Each number is one process on an x86-64 Intel i7-11800H (16 threads), with Rust 1.100.1,
  ikigai-store 0.7.2, oxigraph 0.5.14 and spareval 0.2.10. The calls go through the
  kernel to the ledger and the store, with no HTTP, and the store's budget is raised to
  60 s so that a slow call is timed rather than refused.
- A **cold** call follows a write to the ledger's graph. Each cold number is the median
  of three calls, or one call for the JSON faces at 20,000 and more.
- A **warm** call repeats the request with no write in between.
- One call at a time, on an idle machine, except in `next_under_writes`. These are not
  the operator's tail latencies.

## Step 1: cold and warm, by size

All numbers are in milliseconds, measured on 0.27.6's queries (main at `89169ad`, whose
`next` is 0.27.6's).

| Open items | Face | Cold | Warm | Answer bytes |
|---:|---|---:|---:|---:|
| 1,000 | plain | 68.7 | 0.0 | 10,603 |
| 1,000 | JSON | 167.6 | 0.1 | 274,933 |
| 1,000 | JSON, omit | 160.5 | 0.2 | 229,180 |
| 5,000 | plain | 332.8 | 0.1 | 51,214 |
| 5,000 | JSON | 789.9 | 0.5 | 1,364,768 |
| 5,000 | JSON, omit | 729.6 | 0.6 | 1,137,814 |
| 20,000 | plain | 1,592.2 | 0.1 | 209,509 |
| 20,000 | JSON | 4,100.1 | 1.9 | 5,475,644 |
| 20,000 | JSON, omit | 3,704.0 | 1.6 | 4,563,188 |
| 50,000 | plain | 5,210.4 | 0.3 | 523,086 |
| 50,000 | JSON | 15,257.3 | 4.9 | 13,685,373 |
| 50,000 | JSON, omit | 13,886.5 | 3.9 | 11,404,916 |

"JSON, omit" is `as=application/json omit=body,comments,attribution comments=none`.
`omit=` and `comments=` shape the JSON face only. On the plain face, which is what `next`
answers with no query string, the ledger refuses them.

With this pull request's fix, at 50,000 open items:

| Face | Cold, before | Cold, after |
|---|---:|---:|
| plain | 5,210.4 | 4,611.5 |
| JSON | 15,257.3 | 14,608.0 |
| JSON, omit | 13,886.5 | 13,240.8 |

The fix removes about 0.45 s at 50,000 open items: the offers query, which took 443.8 ms
before and 0.4 ms after (step 4). Below 50,000 open items, the fix's share of a cold call
is smaller than the run-to-run noise of a single sample, which moves by several percent.
The "after" calls at 1,000 to 20,000 open items were measured while another job held a
core of the machine, so they are not shown; the query-level numbers in step 4 are the
fix's effect at those sizes (185.2 ms to 0.4 ms at 20,000).

The JSON face renders every excluded item in full. At 50,000 open items the answer is
13.7 MB, and three quarters of its time is spent loading and rendering records that
nobody ranked. Both faces list every excluded item, by reason.

## Step 2: what grows

The plain `next` at 50,000 open items (100,000 items in all), cold, with the cache off,
before the fix:

| Step | ms | Share |
|---|---:|---:|
| Readiness SELECT | 3,253 | 63% |
| `label` scan | 687 | 13% |
| Standing offers SELECT | 462 | 9% |
| Decoding the readiness rows into items | 390 | 7% |
| Rank (`priority-recency`) | 82 | 2% |
| Blocks graph, cycle check, leverage, partition | 70 | 1% |
| Reload the 3 ranked items whole | 56 | 1% |
| `blocks` scan | 16 | |
| Render the plain face (523 KB) | 4 | |
| `about` scan, mirrors, children, other | 2 | |
| **The whole call** | **5,200** | |

The SELECTs are timed at the store's door, so each includes serializing its answer. The
ledger's own steps are timed around the crate's public functions (`model`, `select`), run
in place of the endpoint over the same invocation. The blocks graph, the cycle check,
leverage and the partition are one function and are timed together: the whole of
`select::ready_at`, less its SELECTs and the decoding.

After the fix, measured the same way (two calls, before and after):

| Step | Before, ms | After, ms |
|---|---:|---:|
| Readiness SELECT | 3,253 / 3,257 | 3,275 / 3,240 |
| Standing offers SELECT | 462 / 509 | 0.6 / 0.6 |
| `label` scan | 687 / 657 | 692 / 671 |
| Everything in the ledger (decoding, graph, rank, reload, render) | 744 / 610 | 743 / 592 |
| **The whole call** | **5,200 / 5,090** | **4,764 / 4,558** |

### The readiness SELECT

This is the query 0.27.6 sends, with the graph and namespaces shortened:

```sparql
SELECT ?item ?kind ?number ?title ?status ?priority ?deferred ?holder ?created
       ?modified ?state ?expires ?awaiting
WHERE { GRAPH <urn:iki:ledger:graph:default> {
  { SELECT ?item ?number ?title ?status WHERE {
      ?item rdf:type ledger:Item ; ledger:number ?number ; dc:title ?title ;
            ledger:status ?status .
      FILTER EXISTS { ?item ledger:status ledger:open } } }
  OPTIONAL { ?item dc:created ?created }
  OPTIONAL { ?item dc:modified ?modified }
  OPTIONAL { ?item rdf:type ?kind . FILTER(?kind != ledger:Item) }
  OPTIONAL { ?item ledger:priority ?priority }
  OPTIONAL { ?item ledger:deferred ?deferred }
  OPTIONAL { ?item ledger:claimedBy ?holder }
  OPTIONAL { ?item ledger:state ?state }
  OPTIONAL { ?item ledger:leaseExpires ?expires }
  OPTIONAL { ?item ledger:awaiting ?awaiting }
} }
ORDER BY DESC(COALESCE(xsd:dateTime(?modified), xsd:dateTime(?created))) DESC(?number)
```

Its cost has two parts:

- **The inner select starts from every item**, closed ones included. It reads each item's
  number, title and status, and then checks `EXISTS` for each one. So the query grows with
  the ledger's history as well as its open set. At 20,000 open items it costs 1,075 ms
  with no closed items, 1,600 ms with 20,000 and 2,769 ms with 80,000 (the shape table
  below). Starting the inner select from `?item ledger:status ledger:open` reads only the
  open items, but it changes the order of the rows, and that order decides `next`'s
  answer for some items (step 4). So it is not in this fix.
- **The nine OPTIONALs are per-item reads.** Each one is a left join on a bound `?item`,
  so the store looks the predicate up once for each open item. That is nine RocksDB reads
  per item on top of the four in the inner select, and every one of them happens whether
  or not the item has the value. Dropping the `ORDER BY` does not change the time
  (3,318 ms against 3,280 ms at 50,000), so the cost is in the reads and the answer, not
  the sort. At 50,000 open items the query takes 3.1 to 3.3 s, or about 65 µs per
  item for 13 columns. That part cannot be made cheaper without reading less of each
  open item, or fewer open items, which is a change in what `next` reads (see the options
  in the pull request).

The plan is inferred from these timings and the earlier join ablation
(`tests/next_benchmark.rs`, `measure_query_joins`). No plan was printed: spareval has no
`EXPLAIN` that the store door exposes.

### The scans

`load_open_for_readiness` fills `label`, `about` and `blocks` with one scan per predicate
over the whole graph (`SELECT ?item ?o WHERE { ?item ledger:label ?o }`), keeping the rows
whose subject is open. With two labels on every item, the `label` scan returns 200,000
rows at 50,000 open items, half of them on closed items, in 0.69 s. It grows with every
label the ledger has ever held. `about` and `blocks` are sparse here and cost almost
nothing.

Ledger #5113 reads the labels from the open items: see "Labels read from the open items
(ledger #5113)" below.

### The standing-offers SELECT

`next` asks which free open items have an offer or a live waiter:

```sparql
SELECT DISTINCT ?item WHERE { GRAPH <…> {
  { ?item ledger:offeredTo ?to } UNION
  { ?place ledger:waitsOn ?item ; ledger:waitExpires ?live . FILTER(?live > "…"^^xsd:dateTime) }
  ?item ledger:status ledger:open .
  FILTER NOT EXISTS { ?item ledger:claimedBy ?held } } }
```

Written this way, the store started from `?item ledger:status ledger:open`, the one
pattern with both its predicate and its object bound, and evaluated the union once for
each open item. That took 444 to 468 ms at 50,000 open items, and 185 ms at 20,000, even
when nothing was offered and no place was live. Written with `FILTER EXISTS { ?item
ledger:status ledger:open }`, the union is evaluated once and the filter checks its few
rows. That takes 0.4 ms, and the solutions are the same: a pattern whose only variable is
already bound keeps or drops a row exactly as `EXISTS` does.

## Step 3: what moves the cold cost at a fixed size

Plain `next`, 20,000 open items, cold (median of three), before the fix. Each row changes
one property of the base queue:

| Shape | Cold ms | Answer bytes |
|---|---:|---:|
| Queue (base: 1 closed per open, 30% claimed) | 1,599.5 | 209,509 |
| No closed history | 1,075.6 | 206,179 |
| 4 closed per open | 2,768.6 | 209,508 |
| Nothing claimed | 1,516.8 | 55,459 |
| 90% claimed | 1,641.4 | 719,635 |
| 90% claimed, every lease expired | 1,611.3 | 1,455,635 |
| No `blocks` edges | 1,568.1 | 209,509 |
| 50% block the next (chains) | 1,631.9 | 356,678 |
| A waiter on every claimed item | 1,627.9 | 209,509 |
| 5 comments per item | 1,820.8 | 209,509 |
| Base, `labels=gpu` | 1,672.6 | 70,178 |
| Base, `without=gpu` | 1,769.4 | 139,789 |

After the fix, for the shapes the fix is about:

| Shape | Cold ms, before | Cold ms, after |
|---|---:|---:|
| Queue (base) | 1,599.5 | 1,509.0 |
| No closed history | 1,075.6 | 1,004.6 |
| 4 closed per open | 2,768.6 | 2,604.3 |

The closed history still costs as much as before: the readiness read and the `label`
scan still visit closed items, and the store's indexes are larger.

These shapes move the cold cost:

- **The open set and the closed history.** At a fixed number of open items, going from
  no closed items to four per open item made a cold `next` 2.6 times slower before the
  fix. A queue's history only grows.
- **Comments** grow the graph and cost a little (+14% for five per item).
- **A label filter** adds one more query and costs a little more. It does not narrow the
  read, because blocked, cycles and leverage are computed over the whole ledger.

These shapes do not move it: the share of items claimed, expired leases, `blocks` edges,
and waiters. They change the size of the answer, because every exclusion is listed, but
not the time to compute it.

### The jump is the cache

`next` is cached until the next write to the store, and until the earliest running lease
or offer ends. ikigai-core 0.5.17 does not merge concurrent misses for one answer
(`Kernel::with_overlap_counting` only counts them). It also drops an answer that a write
cut while the answer was being computed (`cut-in-flight`). So a call is served from the
cache only if a full cold computation fits between two writes. Here, four readers call
plain `next` in a loop for 20 s while one thread writes, before the fix:

| Open items | Write every | Calls | Median ms | p90 ms | Calls under 5 ms |
|---:|---:|---:|---:|---:|---:|
| 1,000 | 200 ms | 997,113 | 0.0 | 0.0 | 995,404 |
| 5,000 | 2,000 ms | 1,411,757 | 0.0 | 0.0 | 1,410,303 |
| 5,000 | 500 ms | 84,448 | 0.0 | 0.0 | 84,139 |
| 5,000 | 200 ms | 232 | 347.0 | 365.8 | 0 |
| 5,000 | 100 ms | 232 | 346.1 | 368.8 | 0 |
| 20,000 | 200 ms | 48 | 1,735.1 | 1,834.6 | 0 |

After the fix, with a write every 200 ms:

| Open items | Calls | Median ms | p90 ms | Calls under 5 ms |
|---:|---:|---:|---:|---:|
| 1,000 | 1,011,478 | 0.0 | 0.0 | 1,009,751 |
| 5,000 | 204 | 371.7 | 415.3 | 0 |
| 20,000 | 52 | 1,666.8 | 1,726.8 | 0 |

The fix lowers the cold cost a little and so moves the cliff a little; it does not
remove it. These "after" runs shared the machine with another job, which is why the
5,000-item row is slower than before.

The change is a cliff, not a slope. At 5,000 open items, a write every 500 ms keeps the
median at the cached cost. A write every 200 ms puts every call at the cold cost, because
no answer survives to be cached. The same cliff is crossed by a ledger that grows past
the point where its cold cost exceeds the gap between writes. On a busy queue the writes
are claims, renewals, comments, hand-backs and closes, from every worker.

So the operator's numbers fit this reading. A median of 75 to 85 ms is either a cold
`next` on a ledger of about a thousand open items, or a mix of cached and cold calls.
1,874 ms on 12-16 is the cold cost of a much larger open set, or of the same set once the
write rate crossed the cold cost. A p90 of 8.8 s and refusals at 15 s are cold calls
under load: many workers computing the same answer at once on a shared CPU, or the JSON
face, which is three times the plain face.

### What I could not determine

- The operator's ledger. Its open and closed counts, the write rate on each day, the face
  their workers ask for (the access log line does not say whether the request carried
  `as=application/json`), and how many workers call `next` at once are all unknown here.
  Those numbers decide which of the readings above happened on 12-16.
- Whether the access log's time includes waiting for gonk's own HTTP handling, and how
  large the plain answer was. At 20,000 open items it is 210 KB, and every exclusion is a
  line.
- Contention. `tests/next_benchmark.rs` measured `next` under CPU load (PR 169). This
  benchmark runs one call at a time, except for the four readers above, and does not
  reproduce a hub's thread pool or the store's write lock held by other writers.
- The store's query plans. They are inferred from timings; the store door has no
  `EXPLAIN`.

## Step 4: the narrow fix

One query is bound tighter. It returns the same solutions as before, and every existing
`next`, readiness, claim queue and policy test passes unchanged. Two tests assert that the
two forms return the same rows:

- `offers_query_forms_agree` runs in the default `cargo test`. It builds a queue of 300 open
  items and 300 closed ones. Offers and live places sit on free open items, claimed items and
  closed items, and some items have only an expired place. Both forms must return exactly
  the free open items with an offer or a live place, and the test checks the fixture holds
  each of those cases.
- `next_query_variants` (manual) asserts the same at its own size, with offers and places
  on 1% of the items each.

The queue fixture behind the timings below has no offer and no place on a free item, so
there both forms return no rows; the time is the cost of finding none.

| Query | 0.27.6, ms | After, ms | Fixture |
|---|---:|---:|---|
| Standing offers SELECT | 443.8 | 0.4 | 50,000 open, 50,000 closed |
| Standing offers SELECT | 185.2 | 0.4 | 20,000 open, 80,000 closed |

In `wait::standing_offers`, "open" is a `FILTER EXISTS` over the union's rows, not a
pattern joined to it.

Two more changes were measured and dropped:

- **Starting the readiness read from the open items.** The inner select starts from
  `?item ledger:status ledger:open` instead of checking `FILTER EXISTS` on every item. It
  returned the same rows as a multiset. It took the query from 1,575 ms to 1,245 ms with
  four closed items per open one, and from 3,280 ms to 3,129 ms with one. The rows come
  out in another order, though, and `load_open_for_readiness` takes an item's
  single-valued fields from the first row the store returns for it. In
  `ranked_answer_matches_original_query`, an item holding two priorities (1 and 4) then
  ranked by the other one, and the test failed. That is a change in what `next` decides.
  It passed once, in a run of an intermediate version of this branch that also changed
  the scans below, and then failed in five runs in a row; why it passed that once was not
  determined. Making this change safe needs a rule for which value an item with several
  values ranks by that does not depend on the store's row order. That is a hub decision.
  Ledger #5112 made that rule and then took the change: see "The readiness read from the
  open items (ledger #5112)" below.
- **Joining the `label`, `about` and `blocks` scans to `status open`.** It saved 0.45 s on
  `label` with four closed items per open one, and 0.05 s with one. But the store then
  starts from the open items and probes each predicate once per item, so a sparse
  predicate got slower: `about` went from 0.3 ms to 298 ms, and `blocks` from 16 ms to
  316 ms. Whether it pays depends on how dense a predicate is, so it is not a narrow fix.

## The readiness read from the open items (ledger #5112)

### In plain words

`next`'s readiness read now starts from the open items instead of testing every item in
the ledger for `status open`. An item holding two values of one field is read by a fixed
rule (`chosen_row` in `src/model.rs`), so the row order no longer decides anything.

On a ledger with a long closed history this saves a real share of the call: a cold `next`
with no filter takes about 13% less at 20,000 open items with four closed for each, and
26% less on the operator's queue (537 open, 12,888 closed). The list of ledgers, which
runs the same read for each ledger, saves 11% and 20%. With one closed item for each open
one it saves about 3%. A `next` narrowed by `kind=` was already cheap (ledger #5111) and
does not change.

The rule for keeping the change was: keep it if it saves at least a tenth of the whole call
on the no-filter `next` or the list of ledgers. It does on both, at the long-history shapes.

### The medians

Cold calls only: each follows a write to the ledger's graph. Milliseconds, the median of 9
calls on each side (3 runs of 3 calls, main and this branch in turns).

| shape | request | main (f4661b7) ms | this branch ms | saved |
|---|---|---:|---:|---:|
| 20,000 open × 1 closed | `next` | 852.9 | 825.0 | 3% |
| 20,000 open × 1 closed | `ledgers` | 925.6 | 895.4 | 3% |
| 20,000 open × 4 closed | `next` | 1,454.0 | 1,258.2 | 13% |
| 20,000 open × 4 closed | `ledgers` | 1,737.1 | 1,544.3 | 11% |
| operator: 537 open, 12,888 closed | `next` | 90.2 | 66.6 | 26% |
| operator: 537 open, 12,888 closed | `next kind=Rare limit=0` | 3.7 | 3.6 | 3% |
| operator: 537 open, 12,888 closed | `ledgers` | 112.4 | 90.4 | 20% |

The operator's shape has 24 closed items for each open one (12,888), close to the
operator's 12,700. The fixture is `Shape::queue` from `tests/next_profile.rs` (see "The
fixture" above), with one item of a rare kind for the operator's shape.

### How it was measured

- **Machine:** Apple M5 Pro (18 cores), 64 GiB of memory, macOS 27.3.1, Rust 1.100.1,
  release profile, ikigai-core 0.5.19, ikigai-store 0.7.3, oxigraph 0.5.14, spareval 0.2.10.
  Both builds resolved the same `Cargo.lock`. Nothing else ran on the machine while the
  samples were taken.
- **Main** is `f4661b7`, extracted with `git archive` into its own directory, with this
  branch's `tests/next_profile.rs` copied in and nothing else, and built into its own target
  directory. ⚠ The two copies build to the same crate hash, so sharing one target directory
  can run one copy's code under the other's name; check the binary before trusting a number.
- **The test** is `next_open_lead` in `tests/next_profile.rs`. It fills each store once under
  `NEXT_PROFILE_DIR` and keeps it, so both builds time the same files. Each run makes one
  untimed call of each request, then times `NEXT_PROFILE_RUNS` cold calls of each.
- **Order:** main then this branch, three rounds, so each side has 9 samples per request.
- Only the plain face was timed, and no warm calls: the change is in the read a cold call
  makes, and a warm call is answered from the cache before that read.

```sh
# in each copy, with its own CARGO_TARGET_DIR, alternating main and this branch three times:
NEXT_PROFILE_DIR=/abs/path/stores NEXT_PROFILE_RUNS=3 \
  cargo test --release --test next_profile next_open_lead -- --ignored --nocapture --test-threads=1
```

### Not done

- 50,000 open items, the JSON faces and warm calls, which the item also lists, were not timed
  in this round's 45 minutes. The commands above time them with a larger `Shape` and
  `("as", "application/json")` added to the requests.

## Labels read from the open items (ledger #5113)

### In plain words

A cold `next` with no filter, or with a filter that admits more than 500 items, now reads the
labels of the open items only (`fill_open_labels` in `src/model.rs`). It used to read every
`label` in the graph and keep the open items' rows, so every label a closed item ever held was
read again on every cold call. `about` and `blocks` are still read by a scan of the whole graph:
they are sparse, and joined to `status open` they cost a probe per open item (step 4 above).

Four forms were timed in one build, in turns. The join from the open items is the fastest with
a long closed history, and within 5% of the scan with none, so it is the one kept:

- 20,000 open items with 4 closed for each (80,000 closed): 1,009 ms, was 1,239 ms (19% less).
- The operator's queue (537 open, 12,888 closed): 27 ms, was 97 ms (72% less).
- 20,000 open with 1 closed for each: 879 ms, was 895 ms (2% less).
- 20,000 open with no closed items: 680 ms, was 662 ms (3% more, inside the 5% allowed).

The answer does not change: every form gave the same bytes in the profile, and
`tests/next_open_lead_oracle.rs` asks every question through the whole read with each form.
A narrowed `next` (500 items or fewer, `fill_readiness_by_values`) does not change. The JSON
face of an unfiltered `next` reads full records of every open item instead
(`select::ready_full_at`, `load_open_items`), whose scans were not changed here.

### The medians

Cold calls of `urn:iki:ledger:next` with no arguments, plain face. Milliseconds, the median of 9
calls per form; "label read" is the label SELECT's time at the store door within the same call.

| shape | form | `next` ms | label read ms | against the scan |
|---|---|---:|---:|---:|
| 20,000 open, 0 closed | scan (0.28.6) | 661.6 | 106.1 | |
| 20,000 open, 0 closed | **join from `status open`** | 680.3 | 124.9 | +2.8% |
| 20,000 open, 0 closed | `FILTER EXISTS` on the scan | 757.5 | 201.6 | +14.5% |
| 20,000 open, 0 closed | `VALUES` lists (5 SELECTs) | 723.1 | 166.3 | +9.3% |
| 20,000 open, 20,000 closed | scan (0.28.6) | 895.4 | 137.1 | |
| 20,000 open, 20,000 closed | **join from `status open`** | 879.4 | 137.6 | −1.8% |
| 20,000 open, 20,000 closed | `FILTER EXISTS` on the scan | 1,097.6 | 355.1 | +22.6% |
| 20,000 open, 20,000 closed | `VALUES` lists (5 SELECTs) | 927.1 | 183.0 | +3.5% |
| 20,000 open, 80,000 closed | scan (0.28.6) | 1,238.6 | 337.6 | |
| 20,000 open, 80,000 closed | **join from `status open`** | 1,008.9 | 164.5 | −18.5% |
| 20,000 open, 80,000 closed | `FILTER EXISTS` on the scan | 1,565.2 | 721.4 | +26.4% |
| 20,000 open, 80,000 closed | `VALUES` lists (5 SELECTs) | 1,060.3 | 214.0 | −14.4% |
| operator: 537 open, 12,888 closed | scan (0.28.6) | 97.2 | 66.2 | |
| operator: 537 open, 12,888 closed | **join from `status open`** | 27.4 | 3.6 | −71.8% |
| operator: 537 open, 12,888 closed | `FILTER EXISTS` on the scan | 75.0 | 52.3 | −22.8% |
| operator: 537 open, 12,888 closed | `VALUES` lists (1 SELECT) | 27.3 | 4.3 | −71.9% |

The rule for keeping a form was: it saves at least 5% of the whole call at 20,000 open and
80,000 closed, and is not more than 5% slower with no closed items. The join saves 18.5% and
costs 2.8%; `VALUES` saves 14.4% and costs 9.3%; `FILTER EXISTS` is slower at every shape but
the operator's, because the store still reads every label and then probes each subject's status.

### How it was measured

- **Machine:** Apple M5 Pro (18 cores), 64 GiB of memory, macOS 27.3.1, Rust 1.100.1, release
  profile, ikigai-core 0.5.19, ikigai-store 0.7.3, oxigraph 0.5.14, spareval 0.2.10. Nothing else
  ran on the machine while the samples were taken.
- **One build, not two.** The four forms are one function (`LabelRead` in `src/model.rs`); the
  shipped form is a constant, and under the non-default `test-hooks` feature a test can choose
  another (`set_label_read_for_tests`). So the "before" (the scan, as 0.28.6 sends it) and the
  "after" ran in the same binary, against the same store files, and the warning above about two
  builds sharing a target directory does not apply.
- **The test** is `next_label_read` in `tests/next_profile.rs`. It fills each store once under
  `NEXT_PROFILE_DIR` (the fixture is `Shape::queue`, "The fixture" above, two labels on every
  item, open or closed) and keeps it. It first makes one untimed call per form and asserts every
  form gives the same answer. Then each of `NEXT_PROFILE_RUNS` rounds writes to the graph and
  makes one cold call per form, in the order scan, join, `FILTER EXISTS`, `VALUES`, so the forms
  take turns.

```sh
NEXT_PROFILE_DIR=/abs/path/stores NEXT_PROFILE_RUNS=9 \
  cargo test --release --test next_profile next_label_read -- --ignored --nocapture --test-threads=1
```

### Not done

- The JSON face and `omit=` on an unfiltered `next` read full records through
  `load_open_items`, which still scans every label, `about`, `blocks`, `parent`, `related` and
  `causedBy` in the graph. Narrowing that read is a separate change with its own measurements.
- 50,000 open items were not timed in this round.

## Narrowed `next` (ledger #5111)

A narrowed `next` (`kind=`, `labels=`, …) reads the admitted items, their open blockers, and
whether each item upstream or downstream of an admitted one is open, rather than every open
item.

### In plain words

- **A filter that admits few items is much faster than 0.27.8.** On the operator's queue
  shape, `kind=` the rare kind went from 181.7 ms to 6.0 ms on the plain face (30x) and from
  768.4 ms to 5.8 ms on the JSON face (132x). At 20,000 open items, a filter that admits 200
  items went from 1.7 s to 0.20 s on the plain face and from 3.9 s to 0.25 s on the JSON face.
  These are 0.27.8 at the merge base (B) against this branch (A), in the same pass.
- **The cutoff.** The narrowed read names every admitted item in `VALUES` lists, so its own
  cost grows with the number of items admitted. The fixed-count filters (`labels=n500` to
  `n2000`) show where it stops paying. On the plain face the crossover is between 750 and
  1,000 admitted at 5,000 open (one and four closed per open), and at or above 1,000 at
  20,000 open. At 1,000 admitted, plain, narrowed (N) against 0.27.8 (B): +79.3 ms (+8%) at
  5,000 × 1, +7.2 ms (+0.3%) at 5,000 × 4, −33.1 ms (−0.7%) at 20,000 × 1 (−1,060.6 ms,
  −21%, on the 5% row, which also admits 1,000) and −458.6 ms (−3.3%) at 20,000 × 4. On the
  JSON face the crossover is between 1,000 and 1,500 admitted, in every shape where 1,500
  was timed. At 20,000 open with four closed per open the 1,500 and 2,000 narrowed reads
  were not timed ("Not done"), so that shape does not place its crossover.
  The crossover moves little with the size of the ledger, and upward. So an absolute count
  below the smallest measured crossover is safe at every measured size, and a fraction of
  the open items would have to differ by size (about 18% at 5,000 open, about 5% at 20,000).
  The cutoff is therefore an absolute count: a filtered `next` that admits **500 items or
  fewer** takes the narrowed reads, and above that it takes the whole-ledger read
  (`select::NARROW_MAX_ADMITTED`). 500 and 750 were both faster narrowed
  on both faces at every measured size. The cutoff stays at 500 because the rule for this
  rework allowed raising it only if 1,000 were faster at every size, and it was not.
- **The plain face reloads above 500 ranked items, in every read.** The profile calls with
  `limit=0`, so the plain face runs `select::complete`. Above `COMPLETE_BY_PAGE = 500` ranked
  items, `model::complete` (`src/model.rs:2610`, `:2635`) reloads every open item with
  `fill_by_scan`, at a cost linear in the whole graph. The merge base has the same code. That
  is why the plain B column jumps from 500 to 750 admitted while the JSON B column stays flat
  (20,000 × 1: plain 1,710.6 → 4,950.5, JSON 3,831.2 → 3,861.0), and why N plain is 3.7 to 22
  times N JSON at 750. The reload costs about (B at 750 minus B at 500, plain) 558 ms at
  5,000 × 1, 1,754 ms at 5,000 × 4, 3,240 ms at 20,000 × 1 and 10,846 ms at 20,000 × 4. N plain
  at 750 is 804, 2,119, 3,848 and 11,857 ms in those four shapes, against N JSON's 217, 252,
  403 and 537 ms. B, A and N pay it alike above 500 ranked items, so N − B still compares the
  reads, but a plain N time above 500 is mostly the reload, and the cost of the narrowed read
  itself is better read from the JSON face. The default `limit=3` never reaches it.
- **Above the cutoff,** a filtered `next` costs what 0.27.8 did. A ÷ B was between
  0.97 and 1.02 for every measured filter above 500 admitted items. The
  noise between two passes run in opposite orders was up to 5.5% for a cell over
  100 ms (see "Noise between passes").
- **Warm calls and answers are unchanged.** Warm calls are within 0.2 ms of 0.27.8's. Every
  answer has the same byte count on every read, B, A and N; the profile asserts it for A and N
  on one store, and the table shows B's.

### The cutoff

B is timed in its own build, on its own store. A and N share one store and one process
(A first, then N with the cutoff forced); every store is filled the same way:

- **B** is 0.27.8: the merge base `7fa1c5d`, with only `tests/next_profile.rs` copied in.
- **A** is this branch, with the cutoff it ships (500).
- **N** is this branch with the narrowed read forced
  (`select::test_hooks::set_cutoff_for_tests`, under the `test-hooks` feature). It is timed
  only for filters that admit at most 2,000 items.

"Read A takes" is what the cutoff picks. All times are in milliseconds. Cold is the median of
three calls, each after a write. Warm is one call repeated. Every call uses `limit=0`.
`labels=s0` admits one item. `n500` to `n2000` admit that many items. `s1`, `s5`, `s10`,
`s20` and `gpu` admit 1%, 5%, 10%, 20% and a third of the open items.

| Shape | Filter (admitted) | Face | Cold B | Cold N | Read A takes | Cold A | A ÷ B | Warm B | Warm A | Answer bytes |
|---|---|---|---:|---:|---|---:|---:|---:|---:|---:|
| operator: 537 open, ~12,900 closed | kind=Rare | plain | 181.7 | 5.6 | narrowed | 6.0 | 0.03 | 0.1 | 0.0 | 116 |
| operator: 537 open, ~12,900 closed | kind=Rare | json | 768.4 | 5.6 | narrowed | 5.8 | 0.01 | 0.1 | 0.0 | 180 |
| 20000 open, 1 closed per open | one item (1) | plain | 1,656.8 | 161.8 | narrowed | 162.4 | 0.10 | 0.1 | 0.1 | 116 |
| 20000 open, 1 closed per open | one item (1) | json | 3,790.6 | 161.3 | narrowed | 163.5 | 0.04 | 0.1 | 0.1 | 180 |
| 20000 open, 1 closed per open | 500 items (500) | plain | 1,710.6 | 302.5 | narrowed | 300.3 | 0.18 | 0.1 | 0.1 | 49382 |
| 20000 open, 1 closed per open | 500 items (500) | json | 3,831.2 | 328.7 | narrowed | 332.7 | 0.09 | 0.2 | 0.2 | 438529 |
| 20000 open, 1 closed per open | 750 items (750) | plain | 4,950.5 | 3,847.7 | whole | 4,855.8 | 0.98 | 0.1 | 0.1 | 79959 |
| 20000 open, 1 closed per open | 750 items (750) | json | 3,861.0 | 403.2 | whole | 3,843.7 | 1.00 | 0.3 | 0.3 | 630283 |
| 20000 open, 1 closed per open | 1000 items (1000) | plain | 4,927.4 | 4,894.3 | whole | 4,914.6 | 1.00 | 0.1 | 0.2 | 97310 |
| 20000 open, 1 closed per open | 1000 items (1000) | json | 3,874.2 | 1,499.5 | whole | 3,933.0 | 1.02 | 0.4 | 0.4 | 873539 |
| 20000 open, 1 closed per open | 1500 items (1500) | plain | 4,956.7 | 7,130.9 | whole | 4,887.8 | 0.99 | 0.1 | 0.1 | 156901 |
| 20000 open, 1 closed per open | 1500 items (1500) | json | 3,971.4 | 5,427.9 | whole | 3,932.5 | 0.99 | 0.5 | 0.5 | 1252705 |
| 20000 open, 1 closed per open | 2000 items (2000) | plain | 5,026.8 | 7,117.0 | whole | 4,917.2 | 0.98 | 0.2 | 0.2 | 209080 |
| 20000 open, 1 closed per open | 2000 items (2000) | json | 4,020.0 | 6,033.6 | whole | 3,939.4 | 0.98 | 0.6 | 0.6 | 1682858 |
| 20000 open, 1 closed per open | 1% (200) | plain | 1,668.0 | 197.3 | narrowed | 199.4 | 0.12 | 0.1 | 0.1 | 5830 |
| 20000 open, 1 closed per open | 1% (200) | json | 3,857.1 | 250.7 | narrowed | 250.3 | 0.06 | 0.1 | 0.1 | 187119 |
| 20000 open, 1 closed per open | 5% (1000) | plain | 5,008.5 | 3,947.9 | whole | 4,911.5 | 0.98 | 0.1 | 0.1 | 94984 |
| 20000 open, 1 closed per open | 5% (1000) | json | 3,956.1 | 475.9 | whole | 3,871.9 | 0.98 | 0.4 | 0.4 | 846514 |
| 20000 open, 1 closed per open | 10% (2000) | plain | 5,069.4 | 7,057.3 | whole | 4,962.4 | 0.98 | 0.2 | 0.2 | 208054 |
| 20000 open, 1 closed per open | 10% (2000) | json | 3,998.2 | 5,905.4 | whole | 3,902.8 | 0.98 | 0.6 | 0.6 | 1659308 |
| 20000 open, 1 closed per open | 20% (4000) | plain | 5,119.5 | — | whole | 4,958.6 | 0.97 | 0.2 | 0.2 | 410243 |
| 20000 open, 1 closed per open | 20% (4000) | json | 4,203.8 | — | whole | 4,138.4 | 0.98 | 1.2 | 1.1 | 3327591 |
| 20000 open, 1 closed per open | 33% (6666) | plain | 5,083.0 | — | whole | 5,050.6 | 0.99 | 0.4 | 0.4 | 665644 |
| 20000 open, 1 closed per open | 33% (6666) | json | 4,372.9 | — | whole | 4,373.5 | 1.00 | 2.0 | 1.9 | 5502659 |
| 20000 open, 4 closed per open | one item (1) | plain | 2,875.8 | 247.7 | narrowed | 251.8 | 0.09 | 0.1 | 0.1 | 116 |
| 20000 open, 4 closed per open | one item (1) | json | 11,995.4 | 251.3 | narrowed | 249.5 | 0.02 | 0.1 | 0.1 | 180 |
| 20000 open, 4 closed per open | 500 items (500) | plain | 2,946.5 | 410.0 | narrowed | 411.3 | 0.14 | 0.1 | 0.1 | 49380 |
| 20000 open, 4 closed per open | 500 items (500) | json | 12,081.2 | 451.7 | narrowed | 458.8 | 0.04 | 0.2 | 0.2 | 438523 |
| 20000 open, 4 closed per open | 750 items (750) | plain | 13,792.8 | 11,857.3 | whole | 13,695.8 | 0.99 | 0.1 | 0.1 | 79959 |
| 20000 open, 4 closed per open | 750 items (750) | json | 12,046.2 | 537.0 | whole | 11,968.9 | 0.99 | 0.3 | 0.3 | 630283 |
| 20000 open, 4 closed per open | 1000 items (1000) | plain | 13,863.3 | 13,404.7 | whole | 13,706.9 | 0.99 | 0.1 | 0.1 | 97310 |
| 20000 open, 4 closed per open | 1000 items (1000) | json | 12,130.3 | 2,061.3 | whole | 11,989.7 | 0.99 | 0.4 | 0.4 | 873539 |
| 20000 open, 4 closed per open | 1500 items (1500) | plain | 14,013.0 | — | whole | 13,820.1 | 0.99 | 0.1 | 0.1 | 156901 |
| 20000 open, 4 closed per open | 1500 items (1500) | json | 12,077.2 | — | whole | not done | — | 0.5 | — | 1252705 |
| 20000 open, 4 closed per open | 2000 items (2000) | plain | 13,920.1 | — | whole | not done | — | 0.2 | — | 209080 |
| 20000 open, 4 closed per open | 2000 items (2000) | json | 12,253.8 | — | whole | not done | — | 0.6 | — | 1682858 |
| 20000 open, 4 closed per open | 1% (200) | plain | 2,868.6 | — | narrowed | not done | — | 0.1 | — | 5832 |
| 20000 open, 4 closed per open | 1% (200) | json | 11,977.5 | — | narrowed | not done | — | 0.1 | — | 187126 |
| 20000 open, 4 closed per open | 5% (1000) | plain | 13,983.7 | — | whole | not done | — | 0.1 | — | 94985 |
| 20000 open, 4 closed per open | 5% (1000) | json | 12,149.5 | — | whole | not done | — | 0.4 | — | 846518 |
| 20000 open, 4 closed per open | 10% (2000) | plain | 13,864.3 | — | whole | not done | — | 0.2 | — | 208055 |
| 20000 open, 4 closed per open | 10% (2000) | json | 12,146.6 | — | whole | not done | — | 0.6 | — | 1659312 |
| 20000 open, 4 closed per open | 20% (4000) | plain | 13,905.9 | — | whole | not done | — | 0.3 | — | 410244 |
| 20000 open, 4 closed per open | 20% (4000) | json | 12,377.7 | — | whole | not done | — | 1.1 | — | 3327595 |
| 20000 open, 4 closed per open | 33% (6666) | plain | 14,062.2 | — | whole | not done | — | 0.4 | — | 665643 |
| 20000 open, 4 closed per open | 33% (6666) | json | 12,665.6 | — | whole | not done | — | 1.9 | — | 5502656 |
| 5000 open, 1 closed per open | one item (1) | plain | 343.6 | 29.6 | narrowed | 24.7 | 0.07 | 0.1 | 0.0 | 116 |
| 5000 open, 1 closed per open | one item (1) | json | 731.0 | 29.0 | narrowed | 25.5 | 0.03 | 0.1 | 0.0 | 180 |
| 5000 open, 1 closed per open | 500 items (500) | plain | 400.6 | 137.8 | narrowed | 136.8 | 0.34 | 0.1 | 0.1 | 54333 |
| 5000 open, 1 closed per open | 500 items (500) | json | 779.5 | 148.5 | narrowed | 140.1 | 0.18 | 0.2 | 0.2 | 424081 |
| 5000 open, 1 closed per open | 750 items (750) | plain | 958.9 | 804.0 | whole | 937.2 | 0.98 | 0.1 | 0.1 | 81810 |
| 5000 open, 1 closed per open | 750 items (750) | json | 786.3 | 216.8 | whole | 792.4 | 1.01 | 0.3 | 0.3 | 632957 |
| 5000 open, 1 closed per open | 1000 items (1000) | plain | 964.6 | 1,043.9 | whole | 956.9 | 0.99 | 0.1 | 0.1 | 104724 |
| 5000 open, 1 closed per open | 1000 items (1000) | json | 808.5 | 465.8 | whole | 803.8 | 0.99 | 0.3 | 0.3 | 834198 |
| 5000 open, 1 closed per open | 1500 items (1500) | plain | 965.4 | 1,616.0 | whole | 960.7 | 1.00 | 0.1 | 0.1 | 158280 |
| 5000 open, 1 closed per open | 1500 items (1500) | json | 827.2 | 1,480.0 | whole | 821.0 | 0.99 | 0.5 | 0.5 | 1253763 |
| 5000 open, 1 closed per open | 2000 items (2000) | plain | 978.2 | 1,670.5 | whole | 984.4 | 1.01 | 0.1 | 0.1 | 208778 |
| 5000 open, 1 closed per open | 2000 items (2000) | json | 864.7 | 1,696.8 | whole | 871.2 | 1.01 | 0.6 | 0.6 | 1669287 |
| 5000 open, 1 closed per open | 1% (50) | plain | 345.8 | 38.5 | narrowed | 36.7 | 0.11 | 0.1 | 0.1 | 1459 |
| 5000 open, 1 closed per open | 1% (50) | json | 741.8 | 56.8 | narrowed | 55.5 | 0.07 | 0.1 | 0.1 | 46810 |
| 5000 open, 1 closed per open | 5% (250) | plain | 380.3 | 83.8 | narrowed | 93.6 | 0.25 | 0.1 | 0.1 | 23541 |
| 5000 open, 1 closed per open | 5% (250) | json | 753.8 | 101.9 | narrowed | 103.2 | 0.14 | 0.1 | 0.1 | 211136 |
| 5000 open, 1 closed per open | 10% (500) | plain | 401.6 | 130.0 | narrowed | 138.7 | 0.35 | 0.1 | 0.1 | 51528 |
| 5000 open, 1 closed per open | 10% (500) | json | 770.4 | 149.9 | narrowed | 148.0 | 0.19 | 0.2 | 0.2 | 413685 |
| 5000 open, 1 closed per open | 20% (1000) | plain | 963.7 | 1,051.2 | whole | 960.3 | 1.00 | 0.1 | 0.1 | 103421 |
| 5000 open, 1 closed per open | 20% (1000) | json | 812.3 | 461.8 | whole | 817.9 | 1.01 | 0.3 | 0.3 | 833193 |
| 5000 open, 1 closed per open | 33% (1666) | plain | 972.4 | 1,532.4 | whole | 980.1 | 1.01 | 0.1 | 0.1 | 174637 |
| 5000 open, 1 closed per open | 33% (1666) | json | 852.2 | 1,439.4 | whole | 847.0 | 0.99 | 0.5 | 0.5 | 1391285 |
| 5000 open, 4 closed per open | one item (1) | plain | 602.6 | 38.7 | narrowed | 39.5 | 0.07 | 0.1 | 0.0 | 116 |
| 5000 open, 4 closed per open | one item (1) | json | 2,028.7 | 39.0 | narrowed | 37.3 | 0.02 | 0.1 | 0.0 | 180 |
| 5000 open, 4 closed per open | 500 items (500) | plain | 661.9 | 172.3 | narrowed | 166.0 | 0.25 | 0.1 | 0.1 | 55183 |
| 5000 open, 4 closed per open | 500 items (500) | json | 2,111.6 | 186.5 | narrowed | 192.1 | 0.09 | 0.2 | 0.2 | 426181 |
| 5000 open, 4 closed per open | 750 items (750) | plain | 2,415.6 | 2,119.1 | whole | 2,396.3 | 0.99 | 0.1 | 0.1 | 83085 |
| 5000 open, 4 closed per open | 750 items (750) | json | 2,150.9 | 252.2 | whole | 2,085.6 | 0.97 | 0.3 | 0.3 | 636047 |
| 5000 open, 4 closed per open | 1000 items (1000) | plain | 2,404.2 | 2,411.4 | whole | 2,377.6 | 0.99 | 0.1 | 0.1 | 106424 |
| 5000 open, 4 closed per open | 1000 items (1000) | json | 2,125.6 | 592.5 | whole | 2,097.8 | 0.99 | 0.3 | 0.3 | 838298 |
| 5000 open, 4 closed per open | 1500 items (1500) | plain | 2,419.5 | 3,051.9 | whole | 2,389.7 | 0.99 | 0.1 | 0.1 | 160831 |
| 5000 open, 4 closed per open | 1500 items (1500) | json | 2,158.8 | 2,739.8 | whole | 2,197.2 | 1.02 | 0.5 | 0.5 | 1259916 |
| 5000 open, 4 closed per open | 2000 items (2000) | plain | 2,413.0 | 3,136.2 | whole | 2,421.7 | 1.00 | 0.2 | 0.2 | 212179 |
| 5000 open, 4 closed per open | 2000 items (2000) | json | 2,204.3 | 3,271.3 | whole | 2,166.4 | 0.98 | 0.6 | 0.6 | 1677530 |
| 5000 open, 4 closed per open | 1% (50) | plain | 600.9 | 54.5 | narrowed | 53.1 | 0.09 | 0.1 | 0.1 | 1507 |
| 5000 open, 4 closed per open | 1% (50) | json | 2,043.4 | 70.1 | narrowed | 68.6 | 0.03 | 0.1 | 0.1 | 47003 |
| 5000 open, 4 closed per open | 5% (250) | plain | 636.1 | 112.0 | narrowed | 117.8 | 0.19 | 0.1 | 0.1 | 23940 |
| 5000 open, 4 closed per open | 5% (250) | json | 2,037.8 | 121.2 | narrowed | 123.0 | 0.06 | 0.1 | 0.1 | 212132 |
| 5000 open, 4 closed per open | 10% (500) | plain | 663.5 | 172.1 | narrowed | 172.3 | 0.26 | 0.1 | 0.1 | 52377 |
| 5000 open, 4 closed per open | 10% (500) | json | 2,109.9 | 181.4 | narrowed | 193.8 | 0.09 | 0.2 | 0.2 | 415681 |
| 5000 open, 4 closed per open | 20% (1000) | plain | 2,398.3 | 2,406.4 | whole | 2,385.1 | 0.99 | 0.1 | 0.1 | 105120 |
| 5000 open, 4 closed per open | 20% (1000) | json | 2,127.4 | 594.5 | whole | 2,133.8 | 1.00 | 0.3 | 0.3 | 837289 |
| 5000 open, 4 closed per open | 33% (1666) | plain | 2,408.7 | 2,978.3 | whole | 2,418.1 | 1.00 | 0.1 | 0.1 | 177470 |
| 5000 open, 4 closed per open | 33% (1666) | json | 2,176.1 | 2,797.8 | whole | 2,146.7 | 0.99 | 0.5 | 0.5 | 1398123 |

### The same count under two filters

At 20,000 × 1, `n1000` and `5%` both admit 1,000 items, and the table's N rows disagree: N JSON
is 1,499.5 against 475.9 ms, and N plain 4,894.3 against 3,947.9 ms. This disagreement is not
explained, and it is open. It does not touch the cutoff: both rows admit more than 500 items
and take the whole read.

One property of the fixture could be involved, and it is a confound whatever the cause.
`pct` (`tests/next_profile.rs:106`) is linear in `k` mod 100, and the `n{count}` labels pick
items by a stride from an offset of the open items' index, while the `s{share}` labels pick
`k` mod `every`. So the share of each label's admitted items that carry a `blocks` edge
(`pct(k, 5, 5)`) differs from the shape's 5% of all items. At 5,000 open (one and four closed
per open): `n500` 10%, `n750` 6%, `n1000` 5%, `n1500` 5%, `n2000` 6%, `s1`, `s5` and `s10`
0%, `s20` 5%. At 20,000 open: `n500` 20%, `n750` 6%, `n1000` 20%, `n1500` 5%, `n2000` 10%,
`s1`, `s5` and `s10` 0%, `s20` 5%. The narrowed read reads each admitted item's blockers and
what it unblocks, so an admitted set with more `blocks` edges plausibly reads more.

The fixture was not changed, because that would mean re-timing every row it touches. At
5,000 open the rows that place the crossover (`n750` and `n1000`) are near the shape's 5%, so
the confound does not touch the smallest crossover, and the 20% row there (5% edges, 1,000
admitted, plain +9%) agrees with `n1000`'s +8%. Only the 20,000-open `n1000` row (20% edges)
is affected, and its bias is toward a lower crossover, so 500 stays safe. The cutoff does not
rest on this: at 500 admitted every filter timed, `n{count}` or share, was faster narrowed.

### Noise between passes

The operator shape, 5,000 × 1 and 20,000 × 1 were timed twice. The first pass ran B, then A
(with N). The second ran A (with N), then B. The noise for each shape is the largest relative
difference between the two passes for the same cell (shape, filter, face and read):

| Shape | Largest difference, any cell | Largest difference, cells over 100 ms |
|---|---|---|
| operator: 537 open, ~12,900 closed | 3.6% (kind=Rare, json, A: 5.8 and 5.6) | 1.3% (kind=Rare, plain, B: 181.7 and 179.3) |
| 20000 open, 1 closed per open | 3.7% (one item (1), json, A: 163.5 and 157.6) | 3.7% (one item (1), json, A: 163.5 and 157.6) |
| 5000 open, 1 closed per open | 36.8% (one item (1), json, N: 29.0 and 21.2) | 5.5% (500 items (500), json, N: 148.5 and 156.7) |

Cells under 100 ms move by more in relative terms, because a few milliseconds of scheduling
are a large share of them. Their absolute differences are under 13 ms.

### How it was measured

- **Machine:** x86-64 Intel i7-11800H (8 cores, 16 threads), 62 GiB of memory, Linux 7.2,
  Rust 1.100.1, release profile (`cargo test --release`), ikigai-core 0.5.18,
  ikigai-store 0.7.3, oxigraph 0.5.14. Both builds resolved the same `Cargo.lock`. One run at
  a time, on a machine with no other load.
- **B** was built from the merge base `7fa1c5d`, extracted with `git archive`, with this
  branch's `tests/next_profile.rs` copied in and nothing else. That commit has no
  `test-hooks` feature, so the file times only the read it ships.
- **A and N** were built from this branch: the file runs with `test-hooks` on, through the
  crate's self dev-dependency.
- **Order:** the first pass ran B then A for each shape, the second (three shapes) ran A
  then B.
- Every "before" here is the merge base, built and timed as above.

```sh
# B (in an extracted copy of 7fa1c5d with tests/next_profile.rs copied in) and A, each:
NEXT_PROFILE_ONLY_OPERATOR=1 cargo test --release --test next_profile next_narrowed -- --ignored --nocapture --test-threads=1
NEXT_PROFILE_SIZES=5000 cargo test --release --test next_profile next_narrowed -- --ignored --nocapture --test-threads=1
NEXT_PROFILE_SIZES=20000 cargo test --release --test next_profile next_narrowed -- --ignored --nocapture --test-threads=1
NEXT_PROFILE_SIZES=5000 NEXT_PROFILE_CLOSED=4 cargo test --release --test next_profile next_narrowed -- --ignored --nocapture --test-threads=1
NEXT_PROFILE_SIZES=20000 NEXT_PROFILE_CLOSED=4 cargo test --release --test next_profile next_narrowed -- --ignored --nocapture --test-threads=1
# The second pass runs the same commands in the other order: this branch (A and N) first,
# then the merge base (B), for the operator shape, 5,000 x 1 and 20,000 x 1.
```

### Not done

Each line is a shape (open items × closed per open), filter, face and read that was not timed in this run's two-hour budget; the next run should time them with the commands above.

- 20,000 x 4, 1500 items, plain, N
- 20,000 x 4, 1500 items, json, A
- 20,000 x 4, 1500 items, json, N
- 20,000 x 4, 2000 items, plain, A
- 20,000 x 4, 2000 items, plain, N
- 20,000 x 4, 2000 items, json, A
- 20,000 x 4, 2000 items, json, N
- 20,000 x 4, 1%, plain, A
- 20,000 x 4, 1%, plain, N
- 20,000 x 4, 1%, json, A
- 20,000 x 4, 1%, json, N
- 20,000 x 4, 5%, plain, A
- 20,000 x 4, 5%, plain, N
- 20,000 x 4, 5%, json, A
- 20,000 x 4, 5%, json, N
- 20,000 x 4, 10%, plain, A
- 20,000 x 4, 10%, plain, N
- 20,000 x 4, 10%, json, A
- 20,000 x 4, 10%, json, N
- 20,000 x 4, 20%, plain, A
- 20,000 x 4, 20%, json, A
- 20,000 x 4, 33%, plain, A
- 20,000 x 4, 33%, json, A
- 50,000 x 1, one item, plain, B
- 50,000 x 1, one item, plain, A
- 50,000 x 1, one item, plain, N
- 50,000 x 1, one item, json, B
- 50,000 x 1, one item, json, A
- 50,000 x 1, one item, json, N
- 50,000 x 1, 500 items, plain, B
- 50,000 x 1, 500 items, plain, A
- 50,000 x 1, 500 items, plain, N
- 50,000 x 1, 500 items, json, B
- 50,000 x 1, 500 items, json, A
- 50,000 x 1, 500 items, json, N
- 50,000 x 1, 750 items, plain, B
- 50,000 x 1, 750 items, plain, A
- 50,000 x 1, 750 items, plain, N
- 50,000 x 1, 750 items, json, B
- 50,000 x 1, 750 items, json, A
- 50,000 x 1, 750 items, json, N
- 50,000 x 1, 1000 items, plain, B
- 50,000 x 1, 1000 items, plain, A
- 50,000 x 1, 1000 items, plain, N
- 50,000 x 1, 1000 items, json, B
- 50,000 x 1, 1000 items, json, A
- 50,000 x 1, 1000 items, json, N
- 50,000 x 1, 1500 items, plain, B
- 50,000 x 1, 1500 items, plain, A
- 50,000 x 1, 1500 items, plain, N
- 50,000 x 1, 1500 items, json, B
- 50,000 x 1, 1500 items, json, A
- 50,000 x 1, 1500 items, json, N
- 50,000 x 1, 2000 items, plain, B
- 50,000 x 1, 2000 items, plain, A
- 50,000 x 1, 2000 items, plain, N
- 50,000 x 1, 2000 items, json, B
- 50,000 x 1, 2000 items, json, A
- 50,000 x 1, 2000 items, json, N
- 50,000 x 1, 1%, plain, B
- 50,000 x 1, 1%, plain, A
- 50,000 x 1, 1%, plain, N
- 50,000 x 1, 1%, json, B
- 50,000 x 1, 1%, json, A
- 50,000 x 1, 1%, json, N
- 50,000 x 1, 5%, plain, B
- 50,000 x 1, 5%, plain, A
- 50,000 x 1, 5%, json, B
- 50,000 x 1, 5%, json, A
- 50,000 x 1, 10%, plain, B
- 50,000 x 1, 10%, plain, A
- 50,000 x 1, 10%, json, B
- 50,000 x 1, 10%, json, A
- 50,000 x 1, 20%, plain, B
- 50,000 x 1, 20%, plain, A
- 50,000 x 1, 20%, json, B
- 50,000 x 1, 20%, json, A
- 50,000 x 1, 33%, plain, B
- 50,000 x 1, 33%, plain, A
- 50,000 x 1, 33%, json, B
- 50,000 x 1, 33%, json, A
- 50,000 x 4, one item, plain, B
- 50,000 x 4, one item, plain, A
- 50,000 x 4, one item, plain, N
- 50,000 x 4, one item, json, B
- 50,000 x 4, one item, json, A
- 50,000 x 4, one item, json, N
- 50,000 x 4, 500 items, plain, B
- 50,000 x 4, 500 items, plain, A
- 50,000 x 4, 500 items, plain, N
- 50,000 x 4, 500 items, json, B
- 50,000 x 4, 500 items, json, A
- 50,000 x 4, 500 items, json, N
- 50,000 x 4, 750 items, plain, B
- 50,000 x 4, 750 items, plain, A
- 50,000 x 4, 750 items, plain, N
- 50,000 x 4, 750 items, json, B
- 50,000 x 4, 750 items, json, A
- 50,000 x 4, 750 items, json, N
- 50,000 x 4, 1000 items, plain, B
- 50,000 x 4, 1000 items, plain, A
- 50,000 x 4, 1000 items, plain, N
- 50,000 x 4, 1000 items, json, B
- 50,000 x 4, 1000 items, json, A
- 50,000 x 4, 1000 items, json, N
- 50,000 x 4, 1500 items, plain, B
- 50,000 x 4, 1500 items, plain, A
- 50,000 x 4, 1500 items, plain, N
- 50,000 x 4, 1500 items, json, B
- 50,000 x 4, 1500 items, json, A
- 50,000 x 4, 1500 items, json, N
- 50,000 x 4, 2000 items, plain, B
- 50,000 x 4, 2000 items, plain, A
- 50,000 x 4, 2000 items, plain, N
- 50,000 x 4, 2000 items, json, B
- 50,000 x 4, 2000 items, json, A
- 50,000 x 4, 2000 items, json, N
- 50,000 x 4, 1%, plain, B
- 50,000 x 4, 1%, plain, A
- 50,000 x 4, 1%, plain, N
- 50,000 x 4, 1%, json, B
- 50,000 x 4, 1%, json, A
- 50,000 x 4, 1%, json, N
- 50,000 x 4, 5%, plain, B
- 50,000 x 4, 5%, plain, A
- 50,000 x 4, 5%, json, B
- 50,000 x 4, 5%, json, A
- 50,000 x 4, 10%, plain, B
- 50,000 x 4, 10%, plain, A
- 50,000 x 4, 10%, json, B
- 50,000 x 4, 10%, json, A
- 50,000 x 4, 20%, plain, B
- 50,000 x 4, 20%, plain, A
- 50,000 x 4, 20%, json, B
- 50,000 x 4, 20%, json, A
- 50,000 x 4, 33%, plain, B
- 50,000 x 4, 33%, plain, A
- 50,000 x 4, 33%, json, B
- 50,000 x 4, 33%, json, A

## The list of ledgers (ledger #5467)

An operator with about 26,300 items reported that reading the list of ledgers
(`urn:iki:ledger:ledgers`) cost about 13 times more after moving to 0.28 than in 0.27.6.

### In plain words

- **The cause.** 0.27.8 added `ready` and `condition_stuck` to each row. For `ready` the list
  runs the whole readiness read behind `next` (`dispatch_ready`, with no filter) for every
  ledger the caller may read. The list is one cached answer, hung from every one of those
  ledgers' graphs, so a write to any of them dropped all of it, and the next read computed every
  ledger again.
- **Where the time goes.** Timed inside the list with every ledger written before the read
  (the benchmark's first case below, `measure_inventory`, quiet machine, three runs): readiness
  is about four fifths of the list, 0.70 s for the 20,000-item ledger and 0.18 s for each
  5,000-item one. The close conditions cost about 0.15 s, all in the one ledger that has
  conditions. The totals cost about 0.12 s for all five, and the standing-offers query under
  0.5 ms per ledger.
- **The fix.** Each row's `ready` is counted from small reads (`select::ready_iris`): the IRIs
  of the open items, the items that are claimed, awaiting or deferred, the `blocks` edges, the
  blockers in other ledgers, the ready conditions and the standing offers, subtracted in Rust.
  None of them loads an item's fields. A `blocks` cycle among open items, a ready condition
  with an open party, or an item with more than one `deferred` value takes the whole read as
  before, so its refusals are word for word. Not one `COUNT` with a `NOT EXISTS` for each
  reason: tried in review, that took 13.7 s.
- **Cached for unwritten ledgers.** Every small read is a kernel sub-request that names no
  instant. The standing-offers query named it (`FILTER(?live > now)`), so it was a new query
  at every instant and never a cache hit; the list now uses a form that compares a place's end in Rust
  (`wait::standing_offers_uncut`); `next` keeps its query word for word. A ledger nobody wrote to answers every read of its row from the kernel's cache.
- **No kept state.** The first round kept each ledger's count with a tape of the reads it came
  from (`Tape`, `ReadyMemo`). With small reads, an unwritten ledger's row costs about 2.1 ms
  (5,000 items, every read a cache hit), four of them about 8.5 ms of a 310 ms read: the most
  a kept count could save. Both are removed.
- **Unchanged:** the fields and numbers of every face, for every caller, and when an offer
  that runs out changes `ready`. `tests/ledgers_ready_oracle.rs` makes 400 random writes
  (claim, release, close, reopen, defer, links inside and across ledgers, wait and offer,
  hand-back, parent links and ready conditions, comments, time passing, and one `blocks`
  cycle) in two ledgers, reads the list after each under root and under a worker, and compares
  every row's count and offer instant with the whole read's: 1,068 rows, 819 from small reads,
  83 with an offer's instant, no difference.

### Where the time goes now

One read of the list after a claim, timed inside it (release build, quiet, Apple silicon,
2026-12-30):

| Ledger | Totals and close conditions | `ready` |
|---|---:|---:|
| one ledger of 26,000 | 38 ms | 213 ms |
| `default` of the five (20,000, written to) | 128 ms | 170 ms |
| each other ledger of the five (5,000, not written to) | 0.01 ms | 2.1 ms |

Of the 213 ms: ready conditions 22 ms, blockers in other ledgers 45 ms, `blocks` edges 19 ms,
and about 127 ms for the open items' IRIs, the held and deferred items and the offers.

### Running it

```sh
cargo test --release --test next_benchmark measure_inventory -- --ignored --nocapture --test-threads=1
```

`measure_inventory`: five ledgers, `default` with 20,000 items (one in 25 with a close
condition) and four with 5,000 each, read under explicit read grants for all five, in the JSON
face, three runs each, quiet and with four CPU-bound threads per core:

- **every ledger written:** a triple about nothing is written to all five graphs, then a read.
- **a claim in the largest ledger:** `claim` of an open item of `default`, then a read.
- **a comment in the largest ledger:** `comment` on that item, then a read.

`measure_inventory_one_ledger_26000`: one ledger of 26,000 items alone; a claim then a read,
and a comment then a read, nine of each, medians.

### What it measured

Before is the whole read for every row (main's `dispatch_ready`, with this branch's offers
query), after is the small reads; same checkout, same machine (Apple silicon, release build),
one after the other on 2026-12-30.

| Case | Whole read | Small reads |
|---|---:|---:|
| one ledger of 26,000: claim, then a read (median of 9) | 573 ms | 260 ms |
| one ledger of 26,000: comment, then a read (median of 9) | 572 ms | 260 ms |
| five ledgers, every ledger written (quiet) | 1.01, 1.01 s | 537, 537 ms |
| five ledgers, claim in the largest (quiet) | 579, 571, 572 ms | 315, 311, 311 ms |
| five ledgers, comment in the largest (quiet) | 573, 569, 571 ms | 311, 308, 310 ms |
| five ledgers, every ledger written (loaded) | 4.12, 4.51, 4.66 s | 1.12, 1.69, 1.58 s |
| five ledgers, claim in the largest (loaded) | 3.08, 2.95, 3.53 s | 1.20, 1.30, 1.36 s |
| five ledgers, comment in the largest (loaded) | 3.09, 3.33, 3.55 s | 1.43, 1.47, 1.28 s |

- The row of the ledger that changed costs less than half of what it did, and a claim or a
  comment costs the same: either cuts every read of that ledger. It still costs about four
  times what 0.27.6's row did (64 ms in the review's measurement), which had no `ready`.
- The first round's numbers (an x86-64 machine shared with other work) are not comparable with
  these and are left out; its "one ledger written" case wrote a triple no real write makes.

### `next` is not slower

`next` runs main's code: its queries are unchanged and nothing is hashed. `measure_next`, 20,000 items, quiet, three runs, same machine,
2026-12-30: main's offers query 478, 473 and 471 ms; this change 473, 471 and 471 ms. At 1,000
and 5,000 items the runs overlap too (58 to 62 ms, 141 to 148 ms).

## The list's ready count from the items held back (ledger #5503)

Ledger #5467 counted each row's ready items by reading the IRI of every open item and
subtracting the ones held back. `select::ready_exceptions` counts the open subjects
(`COUNT(DISTINCT ?item)`) and reads only the exceptions: the open subjects `listed_pattern`
leaves out (a UNION of three `MINUS`), open and claimed or awaiting, open and `deferred`,
`blocks` links whose two ends are open, items an open item of another ledger blocks, and the
ready conditions, which are read only when the graph has a `ledger:readyWhen` (a one-row probe).
"Open" on each exception is a `FILTER EXISTS`. The ready conditions' query already starts from
open items, so its subjects need no lookup: a first version looked them up with `VALUES` and the
case with a condition on 1 item in 10 took 643 ms, slower than before.

Every fallback to the whole read stays: a `blocks` cycle among open items, a ready condition
with an open party, an open item with two `deferred` values.

**Two statuses.** An open item that also has a closed status (a hand edit) is counted by the
small reads, and also by the whole read, which prefers `open` among one subject's statuses
(`model::prefer`, ledger #5112). The gap the item named does not occur on this main, so no
detection read was added; `tests/ledgers_ready_oracle.rs` pins the agreement.

**Totals.** `items` and `open` are left as they were. `measure_inventory_totals_26000` times
each query alone through the store at 26,000 items (3 in 4 open), median of 9, cache defeated
by a write: today's join of every item to its status takes 35 ms. Four counting reads (typed
Item 3.6 ms; typed Item with no status, a `MINUS`, 8.3 ms; open 2.8 ms; open and not typed Item,
a `MINUS`, 7.2 ms) take 22 ms together, or about 19 ms when the open count the ready read
already makes is reused. That saves 13 to 16 ms of a 127 ms row. It is not wired in by this
change: it needs the totals split out of the query that also reads the close conditions, and a
totals oracle with a second counter subject, which did not fit in the time.

### What it measured

Apple silicon Mac, release build, 2026-12-30, same checkout one after the other: before is
main's `src/` (ledger #5467's small reads), after is this change. Medians of 9 for the one-ledger
cases; the five-ledger rows are three runs each.

```sh
cargo test --release --test next_benchmark measure_inventory -- --ignored --nocapture --test-threads=1
cargo test --release --test next_benchmark measure_next -- --exact --ignored --nocapture --test-threads=1
```

| Case | Before | After |
|---|---:|---:|
| one ledger of 26,000 (3 in 4 open): claim, then a read | 262 ms | 127 ms |
| one ledger of 26,000 (3 in 4 open): comment, then a read | 262 ms | 127 ms |
| one ledger of 26,000, 1 in 25 open: comment, then a read | 135 ms | 95 ms |
| one ledger of 26,000, a ready condition on 1 in 10: comment, then a read | 352 ms | 250 ms |
| five ledgers, every ledger written (quiet) | 556, 550, 553 ms | 330, 324, 329 ms |
| five ledgers, claim in the largest (quiet) | 319, 315, 315 ms | 199, 198, 204 ms |
| five ledgers, comment in the largest (quiet) | 315, 314, 313 ms | 193, 192, 202 ms |
| five ledgers, every ledger written (loaded) | 1.07, 1.35, 1.31 s | 577, 875, 882 ms |
| five ledgers, claim in the largest (loaded) | 901 ms, 1.02, 0.96 s | 538, 675, 731 ms |
| five ledgers, comment in the largest (loaded) | 962 ms, 1.19, 1.05 s | 669, 676, 737 ms |

The 1-in-25 case closes items with a status edit after `bulk` (all readiness reads); the
ready-condition case is `bulk_ready_conditions` over the same 26,000 items. Both are
`measure_inventory_one_ledger_26000_cases`.

With very few items open it is slower, since the read for subjects with no number, title or
type looks at every item. One ledger of 20,000 plain items, median of 15: 10 open 38 ms, was
28; 400 open 38, was 31; 1,000 open 39, was 35; 2,000 open 39, was 42; 5,000 open 45 to 48,
was 63 to 65. Many small ledgers gain: 40 ledgers of 20 items list in 3.4 ms after one write
and 56 ms after a write to each, were 5.1 and 86 ms.

`tests/read_cost.rs`: the list of ledgers makes 81 store requests and 70 SELECT rows cold over 8
items per ledger (was 66 and 105), and 156 and 235 over 32 (was 141 and 405). More requests,
each smaller.

**`next` does not change**: its code is untouched. `measure_next`, quiet, three runs: 1,000
items 59, 58, 58 ms before and 61, 57, 57 ms after; 5,000 items 140, 139, 136 ms and 143, 142,
142 ms; 20,000 items 461, 463, 456 ms and 469, 462, 458 ms.

## `next limit=N excluded=none`: the short path (ledger #5114)

Not yet measured. The item asks for cold and warm medians of at least 9, taken in turns, at
20,000 open items with 1 and 4 closed for each, on the operator's shape (537 open, 12,888
closed), with every item at one priority (the walk's worst case: it reads every open item's
keys, then loads N), and with the first ready item behind 0, 10 and 1,000 held ones. None of
these were run in the change that added the path; they are owed.

What is known, from `tests/next_short_cost.rs` (debug build, store requests and SELECT rows,
cold): over 2 open items the short path makes 16 requests and reads 7 rows, the whole read 10
and 3, so on a very small ledger the short path asks the store more. With 40 items added at a
lower priority, the short path reads 8 rows (one more: the new priority among the distinct
ones) and the whole read 43.
