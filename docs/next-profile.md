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
- **Joining the `label`, `about` and `blocks` scans to `status open`.** It saved 0.45 s on
  `label` with four closed items per open one, and 0.05 s with one. But the store then
  starts from the open items and probes each predicate once per item, so a sparse
  predicate got slower: `about` went from 0.3 ms to 298 ms, and `blocks` from 16 ms to
  316 ms. Whether it pays depends on how dense a predicate is, so it is not a narrow fix.

## Narrowed `next` (ledger #5111)

A narrowed `next` (`kind=`, `labels=`, …) reads the admitted items, their open blockers, and
whether each item upstream or downstream of an admitted one is open, rather than every open
item.

### In plain words

- **A filter that admits few items is much faster.** On the operator's queue shape, `kind=`
  the rare kind goes from 113 ms to 3 ms on the plain face and from 495 ms to 3 ms on the JSON
  face. At 20,000 open items, a filter admitting 200 items goes from 1.0 s to 0.14 s (plain)
  and from 2.5 s to 0.17 s (JSON).
- **The cutoff.** The narrowed read names every admitted item in `VALUES` lists, so its cost
  grows with the number admitted, not with the ledger. At 5,000 open items it was faster at 500
  admitted and slower on the plain face at 1,000 (599 ms against 567 ms); at 20,000 open it was
  faster at 200 and at 1,000 admitted and slower at 2,000. A filtered `next` therefore counts
  the admitted set first: at **500 admitted items or fewer** it takes the narrowed reads, and
  above that the whole-ledger read, exactly as 0.27.8 does (`select::NARROW_MAX_ADMITTED`, an
  absolute count). 500 is the largest count every measured row supports; the fixed-count rows
  that would place each crossover within 250 items are listed under "Not done" below. The
  answer is the same bytes on either read, and the rule that a filtered call does not refuse a
  cycle outside what its admitted items reach holds on both.
- **What is and is not faster.** Every measured filter at or under 500 admitted items is
  faster than the whole-ledger read, by 3x to 30x. Above 500 a filtered call takes the
  0.27.8 read, so it costs what 0.27.8 did within noise; that is the claim, not "never
  slower", because the before and after passes below were not run at every size.
- **Warm calls and answers are unchanged.** Warm calls are the same within 0.1 ms. Every
  answer has the same byte count on both reads (the profile asserts it).

### The cutoff

Cold `next` for filters admitting a spread of sizes, each read forced in turn on one store
(through `select::set_cutoff_for_tests`): "before" is the whole-ledger read,
which is the 0.27.8 read; "narrowed" is the narrowed read; "after" is what the cutoff picks.
Cold is the median of 3 calls, each after a write; warm is one call repeated. Milliseconds.
`labels=s0`, `s1`, `s5`, `s10`, `s20` and `gpu` admit one item, 1%, 5%, 10%, 20% and a third
of the open items.

| Shape | Filter (admitted) | Face | Cold, before | Cold, narrowed | Read taken | Cold, after | After ÷ before | Warm, before | Warm, after | Answer bytes |
|---|---|---|---:|---:|---|---:|---:|---:|---:|---:|
| operator: 537 open, ~12,900 closed | kind=Rare (1) | plain | 113.3 | 3.1 | narrowed | 3.1 | 0.03 | 0.0 | 0.0 | 116 |
| operator: 537 open, ~12,900 closed | kind=Rare (1) | json | 495.3 | 3.0 | narrowed | 3.0 | 0.01 | 0.0 | 0.0 | 180 |
| 5000 open, 1 closed per open | one item (1) | plain | 187.6 | 14.4 | narrowed | 14.4 | 0.08 | 0.0 | 0.0 | 116 |
| 5000 open, 1 closed per open | one item (1) | json | 430.9 | 14.4 | narrowed | 14.4 | 0.03 | 0.0 | 0.0 | 180 |
| 5000 open, 1 closed per open | 1% (50) | plain | 188.3 | 18.1 | narrowed | 18.1 | 0.10 | 0.0 | 0.0 | 1459 |
| 5000 open, 1 closed per open | 1% (50) | json | 433.6 | 26.1 | narrowed | 26.1 | 0.06 | 0.0 | 0.0 | 46690 |
| 5000 open, 1 closed per open | 5% (250) | plain | 204.3 | 44.5 | narrowed | 44.5 | 0.22 | 0.0 | 0.0 | 23271 |
| 5000 open, 1 closed per open | 5% (250) | json | 443.8 | 48.7 | narrowed | 48.7 | 0.11 | 0.1 | 0.1 | 210536 |
| 5000 open, 1 closed per open | 10% (500) | plain | 217.7 | 70.3 | narrowed | 70.3 | 0.32 | 0.0 | 0.0 | 50898 |
| 5000 open, 1 closed per open | 10% (500) | json | 453.7 | 76.5 | narrowed | 76.5 | 0.17 | 0.1 | 0.1 | 412485 |
| 5000 open, 1 closed per open | 20% (1,000) | plain | 566.6 | 599.0 | narrowed | 599.0 | 1.06 | 0.1 | 0.1 | 99956 |
| 5000 open, 1 closed per open | 20% (1,000) | json | 477.6 | 247.0 | narrowed | 247.0 | 0.52 | 0.2 | 0.2 | 826543 |
| 5000 open, 1 closed per open | 33% (1,667) | plain | 571.3 | 1,040.0 | whole | 571.3 | 1.00 | 0.1 | 0.1 | 160915 |
| 5000 open, 1 closed per open | 33% (1,667) | json | 739.2 | 1,134.5 | whole | 739.2 | 1.00 | 0.6 | 0.6 | 1364858 |
| 20000 open, 1 closed per open | one item (1) | plain | 1,055.0 | 125.5 | narrowed | 125.5 | 0.12 | 0.0 | 0.0 | 116 |
| 20000 open, 1 closed per open | one item (1) | json | 2,618.8 | 126.5 | narrowed | 126.5 | 0.05 | 0.0 | 0.0 | 180 |
| 20000 open, 1 closed per open | 1% (200) | plain | 1,001.4 | 141.2 | narrowed | 141.2 | 0.14 | 0.0 | 0.0 | 5830 |
| 20000 open, 1 closed per open | 1% (200) | json | 2,544.1 | 166.8 | narrowed | 166.8 | 0.07 | 0.1 | 0.1 | 186999 |
| 20000 open, 1 closed per open | 5% (1,000) | plain | 3,259.7 | 2,602.4 | narrowed | 2,602.4 | 0.80 | 0.1 | 0.1 | 94714 |
| 20000 open, 1 closed per open | 5% (1,000) | json | 2,590.7 | 299.0 | narrowed | 299.0 | 0.12 | 0.3 | 0.3 | 845914 |
| 20000 open, 1 closed per open | 10% (2,000) | plain | 3,258.7 | 4,203.7 | whole | 3,258.7 | 1.00 | 0.1 | 0.1 | 207424 |
| 20000 open, 1 closed per open | 10% (2,000) | json | 2,604.9 | 2,882.5 | whole | 2,604.9 | 1.00 | 0.5 | 0.5 | 1658108 |
| 20000 open, 1 closed per open | 20% (4,000) | plain | 3,237.9 | 5,562.3 | whole | 3,237.9 | 1.00 | 0.2 | 0.2 | 408458 |
| 20000 open, 1 closed per open | 20% (4,000) | json | 2,703.3 | 5,147.3 | whole | 2,703.3 | 1.00 | 0.8 | 0.8 | 3324141 |
| 20000 open, 1 closed per open | 33% (6,667) | plain | 3,286.7 | 7,879.4 | whole | 3,286.7 | 1.00 | 0.2 | 0.2 | 658161 |
| 20000 open, 1 closed per open | 33% (6,667) | json | 2,796.5 | 8,826.9 | whole | 2,796.5 | 1.00 | 1.4 | 1.4 | 5487732 |

This table was measured under the earlier cutoff of 1,000; under the shipped cutoff of 500,
the two "20% (1,000)" rows at 5,000 open and the "5% (1,000)" rows at 20,000 open take the
whole-ledger read, so their "after" is their "before".

Where "Read taken" is `whole`, "after" is the "before" value: that call takes the same read
as 0.27.8 and was not timed a second time.

### How it was measured

- **Machine:** Apple M5 Max, 18 cores, 128 GiB of memory, macOS (Darwin 27.2), release
  profile (`cargo test --release`), ikigai-core 0.5.18, ikigai-store 0.7.3, oxigraph 0.5.14.
  Not an idle machine: other work ran on it during the pass, so treat differences under 10%
  as noise.
- **Before** is this build with the cutoff forced to zero (every filtered call takes the
  whole-ledger read). It is the 0.27.8 read plus an in-memory scope walk over the admitted
  items, not the merge base binary itself.
- **Run count: one pass.** Not done, for want of time in this run: the merge base `7fa1c5d`
  with only the test file copied in, run in both orders; 50,000 open items; four closed per
  open item (`NEXT_PROFILE_CLOSED=4`); a second pass to state the noise. The earlier pass
  (before this cutoff, on the merge base) measured 50,000 open items with `labels=gpu`,
  where the narrowed read was 2.5 to 6.6 times slower; that is a third of the open items,
  far above the cutoff, so those calls now take the whole-ledger read.
- Every call uses `limit=0`.

```sh
NEXT_PROFILE_OPERATOR=1 NEXT_PROFILE_SIZES=5000,20000 cargo test --release --test next_profile next_narrowed -- --ignored --nocapture --test-threads=1
```
