# Ordered listing: keyset pages over a ledger-maintained projection

Ledger #4995. Status: **served behind a switch that is off; the common writers maintain the sets
in their own update (a read of the item's place, then a guarded update).**
This note records the projection's design, its measurements at 5,000 and 10,000 items (and
50,000 where the table below has them) and the verdict on decision 2 (no Oxigraph fork and no
new storage format first). It builds on `docs/design/ordered-read.md` in ikigai-store
(sections "Resource map and equivalence boundary", "Alternatives and upstream" and
"Measurement and acceptance plan").

## What this change ships, and what it does not

Shipped (`src/order.rs`, `src/endpoints.rs`, `src/sparql.rs`, tests `tests/ordered_listing.rs`
and `tests/ordered_listing_off.rs`, neither ignored):

- The key, the trie, the cursor and the page walk, as library code (`ikigai_ledger::order`).
- `SpaceConfig::ordered_listing(bool)`, **off by default** and process-wide: the last
  space that SETS it decides, and a space that never sets it leaves it as it is (so a second
  default `space_with` does not turn it off). Named in the README.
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
- **With the switch on, every write through this crate that names its items maintains their
  places in its own update** (`sparql::update_in`, the one door all ledger writes use, including
  the resend path): it reads each item's place just before the write, names the old entries as
  constants and guards on them (see "Writers"). A write that names no item, or more than
  `order::MAINTAINED_ITEMS` (2), clears the marker in its own update instead. With the switch
  off every write clears it. The request-token records and their sweep write only `replay:`
  nodes and do neither (see "Writers").

Not shipped (Partial or Skipped rows in the pull request): the backfill (ledger #4996: the tests write the sets and marker through the store door as it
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

An item is keyed in all four sets or none. It gets keys only when its `created`, `modified` and
`number` pass the listing's own canonical rules (`model::canonical_timestamp`: the form above, a
year from 1970, a real time and a date the `xsd:dateTime` cast accepts; `model::canonical_number`:
an `xsd:integer`, `0` or up to 18 digits with no leading zero; the writers' SPARQL uses the same
text, and `order::time_digits`, `order::number` and `order::key` mirror it) and each of `created`,
`modified`, `number` and `status` has exactly one value. Otherwise it has no key: it is in no
set, the write that left it so clears the marker (step 4 below), and the listing falls back to
its query, which puts such an item in its unranked tail or sorts it by its `MIN`/`MAX`, once.
Keyed per value, an item with two `created` would stand twice in a created set.

An item with no `modified` at all gets no key either, and the write clears the marker. That is
safe: the listing's own key (`COALESCE(MAX(modified), MIN(created))`) would rank it by its
`created`, and the projection, which cannot, never answers while it is unkeyed; every item this
crate writes has a `modified`, so only a raw store write makes one.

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
place if that is after the cursor, or missed if before it. Served, behind the switch. A walk
across a common writer is answered (`a_walk_over_a_real_writer_is_answered`); a walk across a
write that clears the marker is refused, and restarts on today's query. A cursor's key is
checked before it is used: exactly 35 ASCII digits, `|` and an item IRI of this ledger, or
`InvalidArgument` (`a_forged_cursor_is_refused`).

### Maintenance

A write that changes an item's membership or key deletes its member literal from the old leaf,
prunes the edges that leaves empty, and inserts the five edge quads (idempotent) and the member
literal at the new key, in each set it belongs to, in the same update as the write. See
"Writers" for how it finds the old entries and what it guards on.

### Validity

Any root holder can write the ledger's graph through `urn:iki:store:update`, bypassing the
writers, and older hosts writing the same store do not maintain the projection. So the fast
path cannot trust the projection by construction; it needs a validity marker (written by the
backfill, cleared by any writer that cannot maintain it) and the doctor's check. This is why
the fast path stays off until the backfill item lands.

## Writers

Every ledger write goes through `sparql::update_in` (the `StoreClient::update` family and the
resend path), and each writer passes the IRIs of the items it writes; nothing scans the update's
text, so a comment body quoting an item IRI names no item
(`a_comment_quoting_a_malformed_item_iri_lands_and_keeps_the_marker`). With the switch ON, for
up to `order::MAINTAINED_ITEMS` named items of the live ledger:

**The read.** Just before the write, `update_in` reads each item's place: the `ledger:orderAt`
values of its projection subject `urn:iki:ledger:{ledger}:order:item:{id}` (one
`"{leaf node IRI} {member}"` per set the item is in; no item query sees `order:` subjects, and
nothing goes on the item). A read the store refuses or that cannot be parsed clears the marker
instead, with one stderr line naming the ledger.

**The constants.** The old entries go into the update as constants: the leaf, the member string,
the `orderAt` literal, the nodes and segments of the old paths. The store's scoped door copies,
for each pattern, only the quads that agree with its constants (or with IRIs a `VALUES` block
in the pattern's own group lists), so the update copies this item's place, never the trie.

**The guard and the flag.** The read is outside the write's transaction. So the first operation
checks, inside it, that the item's `orderAt` values are still exactly what was read, and only
then removes the old members and `orderAt` and raises a flag (`ledger:orderGuard true` on the
item's projection subject). Every later operation requires the flag; the last lowers it, so it
never outlives the update. **Race freedom rests on the store's single write lock plus this
guard:** the store applies updates one at a time, so the only window is between this writer's
read and its update, and a second writer that lands there moves the item, the guard sees it, and
this update maintains nothing and clears the marker (`a_place_changed_between_the_read_and_the_write_clears_the_marker`,
through a real writer with a hook in that window). A guard failure leaves the old entries in
place with the marker cleared; the sets are then stale, never torn (`consistent`: every
`orderAt` has its member and every member its `orderAt`), and **the backfill (ledger #4996) must
clear the projection and rebuild it**, not add to it.

`order::maintenance` appends, per item, five operations (four for a new item, which has no old
entries to guard or prune):

1. the guard: when the place is unchanged, delete the old members and `orderAt` and raise the flag;
2. one prune: delete each edge of the old paths below which nothing is left but the removed path
   (no other child on any node from the edge down to the leaf, and no member left in the leaf),
   over `VALUES` tables, so the trie stays equal to a backfill without a cascade of operations
   (a walk also skips an empty leaf: `a_walk_over_empty_leaves_is_correct`);
3. one insert of the new members, edges and `orderAt`, over a `VALUES` table of the four sets
   and one of the five trie levels, with the key computed in the store from the number, status
   and times the writer's own operations just left, exactly as `order::key` computes it, in all
   four sets or none (see "Key");
4. clear the marker when the flag is down (the place changed) or the item is live and got no key;
5. lower the flag (`DELETE DATA`).

### What a write costs and copies

The store counts the algebra of the WHOLE update against 1,024 nodes
(`ikigai_store::budget::MAX_ALGEBRA_NODES`) besides its 1 MiB of text, and only a `DELETE`/`INSERT
… WHERE` counts (`DELETE DATA`, `INSERT DATA` and `VALUES` rows cost nothing). Measured with the
store's own counter (`ikigai_store::budget::measure_update`; `order::tests::the_maintenance_fits_the_stores_algebra_bound`
for one item's maintenance, `the_writers_whole_updates_fit_the_stores_algebra_bound` for whole
updates as sent):

| Update | Nodes before (95bbb1c) | Operations before | Bytes before | Nodes now | Operations now | Bytes now |
|---|---|---|---|---|---|---|
| maintenance, a new item | 245 | 5 | 6,788 | 122 | 4 | 3,908 |
| maintenance, an open keyed item | 476 | 27 | 24,111 | 154 | 5 | 17,877 |
| maintenance, a closed item | 364 | 17 | 15,631 | 152 | 5 | 11,177 |
| append, whole update | 317 | 7 | 11,746 | 194 | 6 | 8,888 |
| comment on an open keyed item, whole | 566 | 33 | 32,552 | 244 | 11 | 25,878 |
| close of an open keyed item, whole | 1,022 | 52 | 60,839 | 700 | 30 | 54,165 |
| `blocks` link between two open keyed items, whole | 1,043 (refused) | 61 | 58,665 | 399 | 17 | 45,317 |
| wait sweep's largest, hypothetical (maintenance of 128 open items alone; no writer sends it now) | 60,928 | 3,456 | 3,094,765 | 19,712 | 640 | 2,293,893 |
| closedAt migration's largest (maintenance of 400 closed items alone) | 145,600 | 6,800 | 6,277,057 | 60,800 | 2,000 | 4,488,557 |

The last two are what maintaining every item they name would cost. The first is hypothetical: the
offers sweep settles one item per update (`wait::settle`) and maintains each, so no writer sends
it now. The closedAt migration is past the cap, so it clears the marker instead and sends its own
operations and one `DELETE WHERE` on the marker.

**The cap: `order::MAINTAINED_ITEMS` = 2.** An item's maintenance is at most 154 nodes, and the
close measured in the table, a PLAIN close of an open keyed item (no close condition, no
`if_digest`, no waiter), is 700 nodes with its one item. Two items keep it at 854, more than 100
under the bound; three would be 1,008. A write that names more items than the cap (the closedAt
migration) clears the marker and lands; it is never refused
(`the_closed_at_migration_at_the_cap_maintains_the_sets`,
`the_closed_at_migration_over_the_cap_lands_and_clears_the_marker`).

**Past the bound (rework 6).** The cap counts items, not size, and "100 spare" holds for the plain
close only:

| Update | Nodes | Operations | Bytes | Outcome |
|---|---|---|---|---|
| `done` close of a claimed item with a close condition, `if_digest` and a waiter, whole (since the merge of main, ledger #5487) | 1,041 | 33 | 69,667 | refused by the store, nothing written; sent again with the marker's clear, lands (`a_conditioned_close_with_if_digest_and_a_waiter_lands`) |
| `about` Sink of 110 targets, with maintenance | 1,107 | 229 | 124,098 | refused by the store, nothing written |
| the same, sent again with the marker's clear | 955 | 225 | 105,764 | lands, marker cleared (`an_about_sink_too_large_to_maintain_lands_and_clears_the_marker`) |

When the store refuses the update that carries maintenance for its algebra bound
(`MAX_ALGEBRA_NODES`) or its text bound (`MAX_SPARQL_BYTES`; this one is also checked in the crate
before sending), `sparql::update_in` sends the writer's own update again with `order::invalidation`
in place of the maintenance. The store refuses on both bounds before it executes anything, so
nothing was written the first time; the write lands as it does with the switch off, and the next
listing takes today's query. No other error is retried. The store's own counter
(`ikigai_store::budget::measure_update`) would let the crate measure first and send once, but it
takes a parsed `spargebra::Update`, and `spargebra` is a dependency of this crate only in tests;
adding it to the library was not wanted, so the resend matches the refusal's bound name instead.
Either fallback prints one stderr line naming the ledger, as a failed place read does. When the
extended text is already past the text bound the crate sends the cleared update once and never
the maintained one (`a_comment_too_large_to_maintain_lands_once_and_clears_the_marker`). The
byte checks in the import and in a conditioned close measure the writer's own update, before the
tail is appended; the fallback covers what the maintenance adds, but not an update within the
clear's own size (about 146 bytes) of the text bound: the clear takes it past the bound, with the
switch on or off, and the store refuses it unwritten, where 0.28.6 accepted it.

**What a write copies** through the scoped door, per named item: the item's own quads (the
insert's and the uniqueness check's patterns), its `orderAt` and guard quads, and, for each old
leaf and each node on its old paths, that node's `orderChild` edges and the leaf's
`orderMember` quads. So **a write still copies every member of each old minute leaf**: 60 items
created in one minute refuse a comment on one of them under `with_max_scoped_copy_quads(200)`
(`a_full_minute_leaf_is_still_copied_whole_by_a_write`). The remedy is the hub's choice (the
pull request's `## Choices for the hub`). The prune of the rework 5 third session also copies the
root node's edges (one per distinct year in each set), which it names through a `VALUES` table
instead of one constant edge.

| Writer | With the switch on | Test |
|---|---|---|
| append (and import, which writes through it) | maintains | `append_maintains_the_sets` |
| edit | maintains | `edit_maintains_the_sets` |
| comment | maintains | `comment_maintains_the_sets` |
| close, reopen | maintains all four sets (`update_moving`) | `close_and_reopen_maintain_the_sets`, `a_close_moves_the_created_sets_and_a_comment_does_not` |
| claim, release | maintains | `claim_and_release_maintain_the_sets` |
| lapse | maintains | `lapse_maintains_the_sets` |
| label add, remove | maintains | `label_add_and_remove_maintain_the_sets` |
| defer, resume | maintains | `defer_and_resume_maintain_the_sets` |
| delete | maintains all four sets (`update_moving`): its live commit is one update naming the item; the archive batches of ledger #5513 (`write_data`) go to the graveyard and the session graph only, so a stop between two batches leaves the item live, at its place, under a true marker | `delete_maintains_the_sets`, `a_delete_and_a_purge_in_batches_maintain_the_sets` |
| purge of a live item | maintains all four sets: the same commit as a delete | `a_delete_and_a_purge_in_batches_maintain_the_sets` |
| question: ask (`asks=true`) | maintains (light: no status change) | `mains_new_writers_maintain_the_sets` |
| question: answer (a note with `answers=`), and what it does to the claim (its `awaiting`) | maintains (light): `awaiting` is no key field | `mains_new_writers_maintain_the_sets` |
| question: withdraw (a hand-back, release, close or reopen ends it) | maintains, as the writer that ends it does | `mains_new_writers_maintain_the_sets` |
| checkpoint (through the comment Sink's one update) | maintains (light) | `mains_new_writers_maintain_the_sets` |
| close with `if_claim_digest` (ledger #5487) | maintains all four sets, as a close; the conditioned close with `if_digest` and a waiter is past the algebra bound since this merge (1,041 nodes) and is sent again with the marker's clear | `mains_new_writers_maintain_the_sets`, `a_conditioned_close_with_if_digest_and_a_waiter_lands` |
| state move (`flight`, the lifecycle Sink) | maintains all four sets (`update_moving`) | `claim_and_release_maintain_the_sets` covers its claim side; rule only for the move |
| import's event replay | maintains all four sets (`update_moving`) | rule only |
| ids' counter and nonce for each ledger (ledger #5399) | not a writer: the nonce and the sequence are held in process memory (`COUNTERS`); the stored append counter is written inside append's own update, which names its item | `append_maintains_the_sets` |
| ledger #5113 (`next`'s labels from the open items) | not a writer: it changes a read only | none needed |
| purge | neither maintains nor clears: it replaces only `recoverable`, `purgedAt`, `purgeReason` and `purgedBy` on a `ledger:Tombstone` (`sparql::update_outside_order_in`) | `a_purge_keeps_the_marker` |
| `blocks` link (two items) | maintains | `a_link_between_two_open_items_lands_and_maintains_the_sets` |
| closedAt migration | maintains up to 2 items; clears past the cap | `the_closed_at_migration_at_the_cap_maintains_the_sets`, `the_closed_at_migration_over_the_cap_lands_and_clears_the_marker` |
| offers sweep: removal of lapsed places | neither maintains nor clears: it deletes only `rdf:type ledger:WaitPlace` and the place's own fields, on place subjects (`sparql::update_outside_order_in`) | `an_offers_sweep_removing_lapsed_places_on_three_items_keeps_the_marker` |
| offers sweep: settling offers | settles one item per update (`wait::settle`) and maintains each; never past the cap | rule only, no test of its own |
| revisit and session migrations | clear when they name no item | rule only, no test of their own |
| request-token record: stale removal, settle; replay receipt sweep | neither maintains nor clears: they write only `urn:iki:ledger:{ledger}:replay:{digest}` nodes, which are neither items nor `order:` subjects, so they cannot move a place (`sparql::update_outside_order_in`; the sweep requires the `replay:` prefix in its own text) | `replay_records_and_their_sweep_keep_the_marker` |

Each `*_maintains_*` test compares every quad under `urn:iki:ledger:default:order:` (the marker
aside) after the write with a fresh backfill, and walks the four sets by cursor against today's
query. `concurrent_writers_on_one_item_all_land_and_leave_the_sets_consistent` runs comment,
close and reopen on one item from four threads; `two_items_sharing_a_minute_leaf_leave_and_enter_it_concurrently`
closes one item while another in the same leaf is reopened; `a_clock_step_leaving_a_fraction_keys_like_a_backfill`
and `a_sole_member_prunes_its_leaf_and_a_shared_leaf_keeps_its_edges` cover fractions and pruning;
`step_5_clears_the_marker_when_an_item_belongs_in_a_set_it_is_missing_from` covers an item with
two values or a non-canonical one. Not covered, and not coverable here: a raw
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
  update; rare writers (import, the revisit and session migrations, a bulk load) clear
  the validity marker and leave the rebuild to the backfill (ledger #4996).

**State of C in this change.** Built for the common writers, as Brian decided on 2026-12-22: a
read of the item's place just before the write, the old entries as constants, and a guard in
the same update that clears the marker when the place changed in between (see "Writers"); no
store change. The rare writers clear the marker; a write naming more than two items does too.

## Measured again after merging main (round 8, 2026-12-31)

**The served page is no longer clearly faster than main's listing.** One cold page of `items`
(limit 50, the default order), through the served code with the switch on, the store reopened
for every sample (`measure_cold_page` in `tests/ordered_listing.rs`, release build, Apple
silicon, rustc 1.100.1, five samples each; items bulk-loaded, a third closed, then backfilled).
"Main's listing" is the same build with the marker removed, so the listing takes its fallback,
which is main's own listing code (e07eefd) as merged here, ledger #4722 included.

| Items | Keyset page, median (samples) | Main's listing, median (samples) |
|---|---|---|
| 5,000 | 306.0 ms (304.2, 304.5, 307.0, 306.0, 306.9) | 209.2 ms (209.2, 209.3, 209.2, 208.5, 208.7) |
| 10,000 | 360.9 ms (359.9, 362.5, 360.9, 360.9, 361.3) | 399.1 ms (398.3, 399.1, 397.3, 400.9, 400.0) |

The selection itself stays flat (the prototype's 0.4 to 1.9 ms above), but the served keyset
page then loads each of its rows with its own read (`model::load_item`, 51 reads for a page of
50) and counts the whole set for the page's `total` (`model::count_items`), and that count grows
with the ledger. At 5,000 items the keyset page is slower than main's listing; at 10,000 it is
about 10% faster. Whether this should land as it is, or only once the page reads its rows in one
query and stops counting the whole set, is the owner's call.

Writers' whole updates with the switch on, after the merge (`the_writers_whole_updates_fit_the_stores_algebra_bound`,
`a_conditioned_close_with_if_digest_and_a_waiter_lands`, `--nocapture`), against the same
writers at 6643f70, before the merge and before the light form:

| Update | Nodes before | Operations before | Bytes before | Nodes now | Operations now | Bytes now |
|---|---|---|---|---|---|---|
| comment on an open keyed item (light form) | 244 | 11 | 25,878 | 346 | 11 | 23,142 |
| plain close of an open keyed item (all four sets) | 700 | 30 | 54,165 | 730 | 30 | 55,503 |
| `blocks` link between two open keyed items (light form, two items) | 399 | 17 | 45,317 | 457 | 17 | 34,805 |
| conditioned close with `if_digest` and a waiter | 1,011, maintained | 33 | 68,245 | 1,041, refused, sent again with the marker's clear | 33 | 69,667 |

The light form costs more algebra than the full one (its safety net reads the item's status,
number and created), and main's own writers grew; it writes fewer bytes, and it no longer copies
the created minute leaves (`a_comment_leaves_a_full_created_minute_alone`).
