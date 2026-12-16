# Ordered listing: keyset pages over a ledger-maintained projection

Ledger #4995. Status: **measured prototype; not served.** This note records the projection's
design, its measurements at 5,000 to 50,000 items and the verdict on decision 2 (no Oxigraph
fork and no new storage format first). It builds on `docs/design/ordered-read.md` in
ikigai-store (sections "Resource map and equivalence boundary", "Alternatives and upstream" and
"Measurement and acceptance plan").

## What this change ships, and what it does not

Shipped: the projection's layout and read, as a prototype inside the pinned harness
`tests/listing_profile.rs` (`projection_selection_by_store_size`, ignored), with a full-walk
equality check against today's SPARQL order on every fixture, and the measurements below.

Not shipped in this change (each is a row marked Partial or Skipped in the pull request): the
projection's maintenance in the crate's writers, the `cursor=` argument and JSON `cursor` field,
the switch, the fallback routing and its tests. No served resource, argument, face, refusal or
stored quad changes, so a host behaves exactly as before and no store needs anything on upgrade.
The verdict below says the layout holds the bound, so those pieces are the next step; they were
not finished inside one worker's time box and are not claimed here.

## The projection

One graph per ledger, `urn:iki:ledger:order:graph:{ledger}` (prototype: `…:graph:default`),
read under the same grant as the ledger's own graph. Four declared sets, the default listing's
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
<urn:iki:ledger:order:set:{set}:node:>            ledger:orderChild  "2026" .   # year
<urn:iki:ledger:order:set:{set}:node:2026>        ledger:orderChild  "12" .     # month
<urn:iki:ledger:order:set:{set}:node:202612>      ledger:orderChild  "16" .     # day
<urn:iki:ledger:order:set:{set}:node:20261216>    ledger:orderChild  "18" .     # hour
<urn:iki:ledger:order:set:{set}:node:2026121618>  ledger:orderChild  "47" .     # minute
<urn:iki:ledger:order:set:{set}:node:202612161847> ledger:orderMember "31000…|urn:iki:ledger:…" .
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

The cursor is the last returned key (in the served form it would also carry the set name and a
listing-shape digest, so a cursor from another filter or sort is refused with
`InvalidArgument`). A page after a cursor walks the cursor's own path, skipping siblings before
it, so a deep page costs what a first page costs. Within one walk no row is returned twice
whose key did not change; an item whose key changes mid-walk moves, and is seen at its new
place if that is after the cursor, or missed if before it. Not served in this change.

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

## Writers that would maintain it

From the endpoints in `src/`, every writer that can change membership, status or the
timestamps: append (and keyed append, the receipt form), import (dated replay), item edits
(title, body, priority and other fields), label add and remove, comment (if it stamps
modified), close, reopen, defer and resume (and the revisit Sinks), claim, release and lapse
(they stamp `claimedModified`/`modified`), lifecycle transitions and moves, condition declare
and remove, acknowledgment, note, delete and purge, the revisit migration and the session
migration. ⚠ This list was read off the endpoint names, not proven writer by writer, and no
writer maintains the projection in this change. **A writer that is not covered means the fast
path must stay off**, and raw store updates are never covered: hence the validity marker.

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
visit every candidate: the whole set). Raw cold samples are in the run logs quoted in the pull
request.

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

**Not measured in this change.** The first 50,000-item run filled the ledger (about 6 minutes)
and then failed in the fixture: its status-closing update, 4,000 items per update, passed the
store's 1 MiB update limit (fixed: 1,500 per update); it has not been rerun. The command is the
one above with `PROFILE_ITEMS=50000` and a fresh `PROFILE_DIR`.

## Verdict

**Holds from 5,000 to 10,000 items; 50,000 not yet measured.** Doubling the ledger doubles
today's selection and PR 167's keyed SPARQL (88 to 182 ms, 86 to 186 ms cold), while the
projection's first and deep-cursor pages stay at 0.4 ms (limit 1) and 1.3 to 2.0 ms (limit 50),
with the same lookups and quads visited, and 3,000,000 unrelated quads do not change them. By
construction a page is five trie lookups to the newest (or the cursor's) minute bucket, then one
lookup per further bucket until the page is full: it grows with the page and the writes per
minute, never with the items. So decision 2 is expected to hold; the 50,000-item run confirms
it, and only a miss there sends the storage extension route back to Brian. One case does grow:
items sharing a minute timestamp (a bulk import stamped alike) share one leaf that is read
whole; a leaf split is the remedy.
