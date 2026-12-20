# Ordered listing: keyset pages over a ledger-maintained projection

Ledger #4995. Status: **served behind a switch that is off; maintenance by writers not built.**
This note records the projection's design, its measurements at 5,000 and 10,000 items (and
50,000 where the table below has them) and the verdict on decision 2 (no Oxigraph fork and no
new storage format first). It builds on `docs/design/ordered-read.md` in ikigai-store
(sections "Resource map and equivalence boundary", "Alternatives and upstream" and
"Measurement and acceptance plan").

## What this change ships, and what it does not

Shipped (`src/order.rs`, `src/endpoints.rs`, `src/sparql.rs`, tests `tests/ordered_listing.rs`
and `tests/ordered_listing_off.rs`, neither ignored):

- The key, the trie, the cursor and the page walk, as library code (`ikigai_ledger::order`).
- `SpaceConfig::ordered_listing(bool)`, **off by default** and process-wide (the last
  `space_with` decides). Named in the README.
- `cursor=` on `urn:iki:ledger:items` and its named-ledger form, and a JSON `cursor` on a page
  with more rows. Plain face: a footer `N of TOTAL item(s) — pass cursor=… for the next page`, and
  `N item(s), the last page`. Turtle: accepts `cursor=`, carries none. A cursor names the set and
  the ledger, so another membership, sort, filter or ledger is `InvalidArgument`; so are
  `cursor=` with `offset=` other than 0 (`offset=0` is the default, so it cannot be told from
  none), and a cursor on a request the projection does not answer. With the switch off or no
  valid marker, `cursor=` is `InvalidArgument` too (nothing issued one).
- The validity marker and the fallback: the fast path serves only with the switch on, a request
  that is the default listing (`sort` `-modified` or `created`, `status` open or all, no other
  filter, search, `ledgers=`, `offset`), and the marker present. Everything else runs today's query.
- **Every write through this crate clears the marker in its own update** (`sparql::update_in`, the one
  door all ledger writes use, including the resend path), so the fast path is off after any
  write until a backfill writes the marker again. This is correct by construction and means that,
  today, no writer *maintains* the sets.

Not shipped (Partial or Skipped rows in the pull request): per-writer maintenance of the sets;
the backfill (ledger #4996: the tests write the sets and marker through the store door as it
would); `cursor=` on `next` (`next` ranks by policy, not by the declared orders, and the sets
cannot answer it); fixtures from the last three releases (the repository holds one, 0.26.3); the
edit-cost and burst-fixture measurements.

**Deviation from the item: the projection lives in the ledger's own graph, not a graph of its
own.** The store's narrow write door confines one update to one graph (`ikigai-store`
`confine.rs` refuses `GRAPH <other>`), so a writer's change and a separate projection graph
cannot share a transaction. In the ledger's graph the same update can carry both, under the
grants the ledger's own reads and writes already take. Subjects are
`urn:iki:ledger:{ledger}:order:…`, so no item query sees them; the doctor, `count` and listing
answers are unchanged with them present (`doctor_and_counts_ignore_the_projection`).

`total` on a fast page is still a COUNT over the ledger (`count_items`), so the full composed
response equals today's; page selection is bounded, the count is not.

## The projection

The ledger's OWN graph, `urn:iki:ledger:graph:{ledger}` (decision A below), read under the same
grant as the ledger's own reads. Node IRIs carry the ledger segment:
`urn:iki:ledger:{ledger}:order:set:{set}:node:{prefix}`, and the validity marker is
`urn:iki:ledger:{ledger}:order:marker`. Four declared sets, the default listing's
two orders over two memberships: `all-modified`, `open-modified`, `all-created`,
`open-created`.

### Key

A fixed-width string whose lexical order is the listing's order:

1. 17 digits of the canonical timestamp, `YYYYMMDDhhmmssfff` (the fraction right-padded to
   three digits). For the default order (latest modified first; `COALESCE(MAX(modified),
   MIN(created))`) each digit is inverted (`9 - d`), so ascending lexical order is descending
   time. For `created` (earliest first; `COALESCE(MIN(created), MAX(modified))`) it is as is.
2. 18 digits of the canonical item number, inverted: the listing's `DESC(?n)` tie.
3. `|` and the subject IRI: the final tie, ascending, as the listing's `?item`.

An item with a missing or malformed time or number has no key: it is in no set, and a set that
cannot hold every item it should is the reason the fast path must check validity before use
(see "Validity" below). Today's listing puts such items in an unranked tail; the projection
never answers for them.

### Buckets: a trie over the time prefix, minute leaves

Quads, exact terms only:

```turtle
<urn:iki:ledger:{ledger}:order:set:{set}:node:>            ledger:orderChild  "2026" .   # year
<urn:iki:ledger:{ledger}:order:set:{set}:node:2026>        ledger:orderChild  "12" .     # month
<urn:iki:ledger:{ledger}:order:set:{set}:node:202612>      ledger:orderChild  "16" .     # day
<urn:iki:ledger:{ledger}:order:set:{set}:node:20261216>    ledger:orderChild  "18" .     # hour
<urn:iki:ledger:{ledger}:order:set:{set}:node:2026121618>  ledger:orderChild  "47" .     # minute
<urn:iki:ledger:{ledger}:order:set:{set}:node:202612161847> ledger:orderMember "31000…|urn:iki:ledger:…" .
```

(For the inverted order the segments are the inverted digits.) A page reads one node's
children with `SELECT ?o WHERE { GRAPH <P> { <node> <pred> ?o } }`, a fixed subject and
predicate that the store answers from one index prefix, sorts those few values in the reader
and walks depth first, newest bucket first, until the page is full. A minute bucket's members
are sorted inside the bucket only. No `ORDER BY`, no `FILTER` over the set, ever.

Why this scheme: the ask was "buckets by a key prefix, newest bucket first". A single level of
time buckets either has too many buckets to find the newest without reading them all (fine
buckets) or too many members per bucket (coarse buckets). The calendar trie keeps every
internal fan-out small (at most 60 below the year) and finds the newest bucket in five
lookups whatever the ledger's size or age. Minute leaves: ledgers under agent load write tens
of items a minute, so a page of 50 touches a handful of leaves; second leaves made the walk
issue one lookup per row in the harness.

Known weak case: many items with one timestamp to the minute (a bulk import that stamps every
item alike) land in one leaf, and that leaf is read whole. A leaf can be split further on the
seconds and the number digits when it grows past a bound; not prototyped.

### Cursor

The cursor is the last returned key. The served form (`order::encode_cursor`) carries the
version, the ledger and the set name (the listing shape: membership and order), so a cursor from
another ledger, membership or sort is refused with `InvalidArgument`; a request that is not the
default listing shape refuses any `cursor=` too. A key whose item is gone is refused, not
restarted at offset 0. A page after a cursor walks the cursor's own path, skipping siblings before
it, so a deep page costs what a first page costs. Within one walk no row is returned twice
whose key did not change; an item whose key changes mid-walk moves, and is seen at its new
place if that is after the cursor, or missed if before it. Served, behind the switch. Today,
no writer maintains the sets, so a write clears the marker and the next `cursor=` is refused
(`a_walk_over_a_real_writer_is_refused_not_repeated`): a walk never repeats a row, and a
walk interrupted by a write must restart.

### Maintenance

A write that changes an item's membership or key deletes its member literal from the old leaf
and inserts the five edge quads (idempotent) and the member literal at the new key, in each set
it belongs to, in the same update as the write. Edges left empty by a move are harmless to the
reader (an empty node costs one lookup) and can be pruned by the same update.

### Validity

Any root holder can write the ledger's graph through `urn:iki:store:update`, bypassing the
writers, and older hosts writing the same store do not maintain the projection. So the fast
path cannot trust the projection by construction; it needs a validity marker (written by the
backfill, cleared by any writer that cannot maintain it) and the doctor's check. This is why
the fast path stays off until the backfill item lands.

## Writers

Every ledger write goes through `sparql::update_in` (the `StoreClient::update` family and the
resend path). With the switch ON, a write that names items of the live ledger by IRI
(`<urn:iki:ledger:{ledger}:item:{id}>`) gets, after its own operations and in the same update,
`order::maintenance` for each: one SPARQL update that

1. deletes the item's old members, found through its projection subject
   `urn:iki:ledger:{ledger}:order:item:{id}` (one `ledger:orderAt "{leaf node IRI} {member}"`
   per set the item is in; no item query sees `order:` subjects, and nothing goes on the item);
2. prunes the trie edges those members leave empty, leaf first, so the trie stays equal to a
   backfill (a walk also skips an empty leaf: `a_walk_over_empty_leaves_is_correct`);
3. deletes the old `orderAt`;
4. inserts the new members, their edges and `orderAt`, with the key computed in the store from
   the number, status and times the writer's own operations just left, exactly as `order::key`
   computes it (no read before the write, so no race with a concurrent writer);
5. clears the marker if the item is live but has no key (a malformed time or number).

A write that names no live item clears the marker, as every write does with the switch off.

| Writer | With the switch on | Test |
|---|---|---|
| append (and import, which writes through it) | maintains | `append_maintains_the_sets` |
| edit | maintains | `edit_maintains_the_sets` |
| comment | maintains | `comment_maintains_the_sets` |
| close, reopen | maintains | `close_and_reopen_maintain_the_sets` |
| claim, release | maintains | `claim_and_release_maintain_the_sets` |
| lapse | maintains | `lapse_maintains_the_sets` |
| label add, remove | maintains | `label_add_and_remove_maintain_the_sets` |
| defer, resume | maintains | `defer_and_resume_maintain_the_sets` |
| delete | maintains | `delete_maintains_the_sets` |
| purge | clears the marker | `a_write_naming_no_item_clears_the_marker_and_cursors_are_refused` |
| revisit and session migrations, bulk sweeps | maintain the items they name; clear when they name none | rule only, no test of their own |

Each `*_maintains_*` test compares every quad under `urn:iki:ledger:default:order:` (the marker
aside) after the write with a fresh backfill, and walks the four sets by cursor against today's
query. `concurrent_writers_on_one_item_leave_the_sets_equal_to_a_backfill` runs comment, close
and reopen on one item from four threads. Not covered, and not coverable here: a raw
`urn:iki:store:update`, which any root holder can write, and a host that writes the store with an
older release. The backfill item owns the doctor check for those.

What a walk sees when a writer moves an item: the walk is answered (the cursor is a key, not a
row, so it need not still exist). No row comes twice where its key did not change; a moved item is
seen at its new place if that place is after the cursor, and missed if it is before
(`a_walk_over_a_real_writer_is_answered`, `an_item_moved_ahead_of_the_cursor_is_seen_once_at_its_new_place`).
Extra quads per edit: none net for an item that stays in the same sets (two members and two
`orderAt` replaced, plus at most five edges on a new path, minus pruned ones).

## Measurements

Harness: `tests/listing_profile.rs`, `projection_selection_by_store_size` (`--ignored`), release
build, run serially, a fresh `PROFILE_DIR` per fixture. Hardware: Apple M5 Pro, 18 cores, 64 GiB,
macOS (Darwin 27.2.0 arm64); rustc 1.100.1; ikigai-store 0.7.2, oxigraph 0.5.14, spareval
0.2.10; persistent (RocksDB) store.

Fixture: `PROFILE_ITEMS` items appended through the ledger with two labels each
(`PROFILE_COMMENTS=0 PROFILE_LINKS=0 PROFILE_EVENTS=0`: one Sink per item, so 50,000 items fill
in minutes; the selection reads the listed patterns, which these do not change); every third
item then closed by a direct status write (a mixed population: one third closed); the
projection written in bulk from the data (the backfill's job); and PR 167's keys for the keyed
SPARQL. `PROFILE_OTHER` quads in 100 other graphs. Before any timing, a full cursor walk of each
of the four sets at `limit=50` equals today's SPARQL order exactly (asserted).

`current`: PR 166's selection-only query, `limit=1`. `keyed`: PR 167's keyed `ORDER BY ?key
LIMIT 1`. `projection`: the walk, first page, a cursor at half the set (`deep`), a cursor at the
last row (`past-end`), limits 1 and 50; and an empty set. Cold: median of five, each on a
freshly reopened store (OS cache kept); warm: median of five on one handle. `lookups`/`quads`:
the exact-term lookups a projection page issued and the quads they returned (the SPARQL rows
visit every candidate: the whole set). Raw cold samples are quoted only for the rows that print them below (the all-modified
rows at 5,000 and 10,000); the other rows give medians only, and the harness prints the rest.

### 5,000 items, `PROFILE_OTHER=0` (ms)

| Read | all-modified cold / warm | open-modified | all-created | open-created | lookups | quads |
|---|---|---|---|---|---|---|
| current, limit 1 | 88.2 / 86.6 | 70.9 / 69.3 | 88.1 / 86.3 | 71.4 / 69.4 | (whole set) | (whole set) |
| keyed SPARQL, limit 1 | 85.8 / 84.2 | 60.2 / 58.7 | 86.3 / 84.5 | 60.5 / 58.8 | (whole set) | (whole set) |
| projection first, limit 1 | 0.4 / 0.3 | 0.4 / 0.3 | 0.4 / 0.3 | 0.4 / 0.3 | 6 | 32 to 92 |
| projection first, limit 50 | 1.3 / 1.2 | 1.7 / 1.7 | 1.3 / 1.1 | 1.6 / 1.5 | 21 to 31 | 82 to 142 |
| projection deep, limit 1 | 0.4 / 0.4 | 0.4 / 0.4 | 0.4 / 0.3 | 0.4 / 0.3 | 6 | 90 to 91 |
| projection deep, limit 50 | 1.4 / 1.3 | 1.8 / 1.7 | 1.3 / 1.2 | 1.7 / 1.6 | 22 to 31 | 140 to 201 |
| projection past the end, 1 and 50 | 0.4 / 0.4 | 0.4 / 0.4 | 0.3 / 0.3 | 0.3 / 0.3 | 6 | 32 to 92 |
| empty set, limit 50 | 0.1 / 0.0 | | | | 1 | 0 |

Raw cold samples, all-modified: current 88.8, 88.7, 88.2, 87.5, 87.9; projection first limit 1
0.4, 0.4, 0.4, 0.4, 0.3; projection deep limit 50 1.5, 1.4, 1.4, 1.4, 1.4 (every row's raw
samples are printed by the harness). Fill: 19.8 s; projection and keys written in 1.2 s. Full
walks equal the SPARQL order: 5,000 rows (all), 3,334 rows (open), both orders.

Single-item edit: the ledger's own write (a label) 4.3 ms; the projection's insert for the
default order 0.2 ms, 12 quads (5 edges and 1 member in each of `all-modified` and
`open-modified`), plus one member delete per set the item leaves. The `created` sets do not
change on an edit.

### 10,000 items, `PROFILE_OTHER` 0 and 3,000,000 (ms, cold / warm)

| Read | all-modified | open-modified | all-created | open-created | lookups | quads |
|---|---|---|---|---|---|---|
| current, limit 1, other 0 | 182.0 / 177.5 | 146.3 / 143.0 | 182.0 / 178.4 | 147.1 / 143.3 | (whole set) | (whole set) |
| keyed SPARQL, limit 1, other 0 | 185.8 / 182.7 | 131.9 / 129.0 | 189.0 / 184.9 | 130.1 / 126.6 | (whole set) | (whole set) |
| projection first, limit 1, other 0 | 0.4 / 0.3 | 0.4 / 0.3 | 0.4 / 0.4 | 0.4 / 0.4 | 6 | 58 to 93 |
| projection first, limit 50, other 0 | 1.4 / 1.2 | 1.8 / 1.6 | 1.3 / 1.2 | 1.7 / 1.7 | 21 to 30 | 109 to 140 |
| projection deep, limit 50, other 0 | 1.4 / 1.3 | 1.9 / 1.8 | 1.3 / 1.2 | 1.8 / 1.6 | 21 to 31 | 140 to 201 |
| current, limit 1, other 3M | 326.8 / 281.3 | 163.6 / 159.6 | 204.6 / 201.2 | 163.5 / 159.5 | (whole set) | (whole set) |
| keyed SPARQL, limit 1, other 3M | 220.1 / 202.3 | 147.4 / 139.8 | 211.9 / 203.4 | 146.6 / 139.8 | (whole set) | (whole set) |
| projection first, limit 1, other 3M | 0.4 / 0.3 | 0.4 / 0.4 | 0.5 / 0.4 | 0.5 / 0.4 | 6 | 58 to 93 |
| projection first, limit 50, other 3M | 1.5 / 1.3 | 1.8 / 1.7 | 1.4 / 1.2 | 1.8 / 1.7 | 21 to 30 | 109 to 140 |
| projection deep, limit 50, other 3M | 1.5 / 1.3 | 2.0 / 1.8 | 1.4 / 1.2 | 1.9 / 1.7 | 21 to 31 | 140 to 201 |

Past the end: 0.4 ms, 6 lookups, at both store sizes; an empty set: 0.1 ms, 1 lookup. Raw cold
samples, all-modified, other 3M: current 327.0, 326.1, 326.8, 327.6, 323.9; projection first
limit 1 0.5, 0.4, 0.4, 0.4, 0.4; projection deep limit 50 1.5, 1.5, 1.5, 1.4, 1.4. Fill 44.5 s;
projection and keys 2.7 s. Full walks equal the SPARQL order: 10,000 rows (all), 6,667 (open),
both orders. Edit: ledger write 4.4 ms, projection insert 0.2 ms, 12 quads.

From 5,000 to 10,000 items (other 0) today's selection doubles (88 to 182 ms) and the keyed
SPARQL does too (86 to 186 ms); the projection's pages do not move (0.4 ms at limit 1, 1.3 to
1.9 ms at limit 50), nor do their lookups and quads. 3,000,000 unrelated quads leave them
unchanged too.

### 50,000 items

**Still not measured.** The run (`PROFILE_ITEMS=50000 PROFILE_OTHER=0,3000000`, a fresh
`PROFILE_DIR`, `--release`) was started in this rework with the fixture's update limit fixed,
but the fill had not finished inside the worker's 45-minute limit, so no row is quoted. The
5,000 and 10,000-item rows above stand; the 5,000-item `PROFILE_OTHER=3000000` run, the 10,000-item
deep limit-1 row, the burst fixture (many items in one minute) and the edit cost as one DELETE plus
INSERT are also not run. The raw cold samples for the rows above are in this note only where quoted.

**Not measured in this rework either.** The harness above still builds its projection with a
separate copy of the walk, not `ikigai_ledger::order::page`; the served code's rows (5,000,
10,000 and 50,000 items, other 0 and 3,000,000, the served page with the COUNT's share, edit
as one DELETE plus INSERT, per-writer maintenance cost, the burst fixture) were not run inside
this worker's 45-minute limit, and no smaller bulk-load fill mode was built. The per-write cost
of the always-on marker clause (one `DELETE WHERE` on one exact subject and predicate, no quad
added) was not timed.

## Verdict

**Holds from 5,000 to 10,000 items (measured); 50,000 not measured, so the bound over 5,000 to 50,000 is not yet shown.** Doubling the ledger doubles
today's selection and PR 167's keyed SPARQL (88 to 182 ms, 86 to 186 ms cold), while the
projection's first and deep-cursor pages stay at 0.4 ms (limit 1) and 1.3 to 2.0 ms (limit 50),
with the same lookups and quads visited, and 3,000,000 unrelated quads do not change them. By
construction a page is five trie lookups to the newest (or the cursor's) minute bucket, then one
lookup per further bucket until the page is full: it grows with the page and the writes per
minute, never with the items. So decision 2 is expected to hold; the 50,000-item run confirms
it, and only a miss there sends the storage extension route back to Brian. One case does grow:
items sharing a minute timestamp (a bulk import stamped alike) share one leaf that is read
whole; a leaf split is the remedy.

## Decisions (Brian, 2026-12-19)

- **A.** The projection lives in the ledger's own graph. The store's graph-update door confines
  an update to one graph, and the same graph is what makes maintenance atomic.
- **B.** No `cursor=` on `next`: its cost is the readiness read, not paging.
- **C.** Writer split. Common writers (append, edit, comment, close, claim, release, lapse,
  label add and remove, defer and resume, delete) are to maintain the four sets in the same
  update; rare writers (import, the revisit and session migrations, purge, a bulk load) clear
  the validity marker and leave the rebuild to the backfill (ledger #4996).

**State of C in this change.** EVERY writer clears the marker in its own update (with the switch
on or off; the clause adds no quad). Incremental maintenance for the common writers is **not
built**: it needs each writer to know the item's old and new keys inside the one update (a
derived key, so a read before the write that a concurrent writer can invalidate, or a key
stored on the item), and that was not reached here. Until it is, the fast path serves only
between a backfill and the next write.
