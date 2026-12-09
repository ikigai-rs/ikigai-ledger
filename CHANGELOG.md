# Changelog

## 0.27.5

- A claim and every other removal of a place in a queue no longer cost more as the ledger grows (ledger #4819). **Upgrade:** No stored data changes or migration are needed.

- `items` and `count` accept inclusive `modified_since` and `created_since` date filters, including on a `ledgers=` union (ledger #4738). Filters apply before paging and combine with existing filters. The README explains closes, deletes and back-dated imports.

## 0.27.4

- `next` binds open subjects before joining readiness fields and decodes store results directly, reducing work under CPU contention (ledger #4761). It retains the previous ranking, exclusions and output; no stored data changes.

## 0.27.3

- `next`, `stalled`, `counts`, the doctor and an item's wait queue are cacheable again on ikigai-core 0.5.9 and later (ledger #4762). Core 0.5.9 recomputes every answer that reads world time through `Invocation::now()` ("read the live clock" in `urn:kernel:uncached`), so these reads were recomputed on every request and the conformance suite failed. Each now computes at a pinned temporal corridor's instant (`pinned_now`), where it is cacheable outright, or else at operational time (`operational_now`), and declares itself valid until the earliest instant time alone changes it: the soonest running lease, offer or wait place to end, a hand-back passing `awaiting-age`, the policy's own horizon, or the next UTC midnight for `counts`. An offer is bounded by its waiter's place as well as its own end, since an offer to a lapsed place is no offer; an offer the read itself makes up (a free item whose recorded offer ended unclaimed, before a sweep) shows an end that moves with the read, so `next` and the wait queue are not kept past the instant they were computed while one is shown. A write still cuts each one. Every answer is the same as before; `checked_at`, `generated_at` and the doctor's `checked: … at` name the moment the cached answer was computed. Works with ikigai-core 0.5.7 and later (`tests/clock_validity.rs`).

## 0.27.2

- A listing sorted by one timestamp (`created`, `-created`, `modified`, or the default `-modified`) reads the candidates for its page, not every matching item's record (ledger #4722). The store selects the first `offset + limit` items whose numbers and timestamps it orders exactly as the reader does, plus every matching item with a value it may order otherwise (a zone offset, no zone, more than millisecond precision, an invalid date, a doubled number), and the listing sorts and cuts those with its own sort. The page, its order, its ties and `total` are what sorting the whole match gives (`tests/timestamp_page.rs`). This also fixes `-modified` on a hand-edited ledger, which used to order its page by the store's reading of such a value rather than the reader's. Multi-key sorts, `priority`, `number`, `landing` and `relevance` read as before.

## 0.27.1

- A link to a live item in another ledger the caller may read carries the target's `ledger`, its `number` and a `display` of `<ledger>#N` (always with the name, so `default#N`), in the item document and in listing rows (ledger #4723). The numbers come in one batched query per target ledger. A target in a ledger the caller may not read, or not a live item, keeps `null`; `ledger` is absent for a same-ledger target, whose reference is unchanged byte for byte.

## 0.27.0

- Moved to ikigai-core 0.5.7.

## 0.26.4

- ⚠ **`wait` and `offers` are now reserved ledger names.** An existing ledger named `wait` or `offers` becomes unreachable on upgrade (`urn:iki:ledger:wait:item:5` is now item 5's queue in the default ledger), as with `stalled` and `lapse`. Rename such a ledger before upgrading.
- A fair claim queue (ledger #4455; the design is `docs/design/fair-claim-queue.md`): `urn:iki:ledger:{ledger}:wait:item:{id}` lists an item's live waiters in order (under `read:`), joins or renews a place (under `claim:` or `write:`; a free item nobody else is offered is claimed at once) and leaves one (with a release's principal rules). A release offers the item to the first live waiter in the same update, and the claim guard refuses anyone else while the offer stands; an offer nobody takes passes to the next waiter, written by the next claim, join or leave, or by the dispatcher's new `sink urn:iki:ledger:{ledger}:offers` (under `close:` or `write:`). `next` leaves an offered item out with `why: "offered"`, and takes `waiter=`. New vocabulary terms: `ledger:WaitPlace`, `ledger:waitsOn`, `ledger:waiter`, `ledger:waiterPrincipal`, `ledger:askedAt`, `ledger:waitSeq`, `ledger:waitExpires`, `ledger:waitPoll`, `ledger:offeredTo`, `ledger:offerExpires`, `ledger:offerAfterEpoch`. A claim under `close:` or `write:` (the dispatcher's override) passes a standing offer, voids it and names it on its claim event as `ledger:overrodeOffer`. An offer to a place that lapsed stands for nobody, and an ended offer passes to the next live waiter by one rule the claim guard, `next` and the queue's read share, whether or not a sweep has run. Closing an item removes its offer and its places in the same update, and a place a join added while the close was being written is taken once the close has landed, so no place outlives a close. Additive: a store written by an older release loads and behaves as before (`tests/claim_queue.rs`, over a 0.26.3 dump), and an empty queue changes nothing.
- The transition feed, the ledger's outbox (ledger #4116): `source urn:iki:ledger:{ledger}:transition after={n} limit={k} epoch={e}`, under the ledger's read grant. Each filing, claim, release, hand-back, lapse, close and reopen writes an immutable entry `…:transition:seq:{n}` in the same store update as the state it records, numbered from 1 in commit order per ledger, with the item, the kind, the item's claim epoch, the principal of the write and the authored time (for display only). The JSON face has the layer feed's shape, `{ledger, epoch, last, entries}`: `last` is how far the read got, so a follower moves past a gap, and a cursor past the head or from another feed epoch is refused as Conflict. Delete and purge leave the entries whole.
- `transition` is a reserved ledger name.
- Upgrade: a store written before this release starts its feed at head 0 with no backfill of earlier transitions; a ledger already named `transition` can no longer be reached by name.

## 0.26.3

- A `caused-by` link kind: a defect item can name the item that introduced it, in the same ledger or across ledgers (an informational link; it never blocks), with the vocabulary term `ledger:causedBy`, and a close can record its causes (ledger #4337).
- Search: an indexed phrase falls back to the RDF scan when a field holds a character the regex tables do not yet classify, so a phrase next to a newly assigned letter is still found; relevance lets the store tokenize the original query, so a word such as `İstanbul` scores above zero. Face and refusal text are unchanged.

## 0.26.2

- Refuse unreadable optional arguments instead of silently using defaults. Callers that sent an invalid value and previously received the default now receive a refusal. No persisted state changes.
