# Design: a ledger-level halt that `next` and `claim` honor

Status: **proposed**. This is the spike for ledger #4753 and is not built. Nothing in it is
implemented, and nothing is built until the maintainer approves the recommendation at the end.

## Decisions for the owner

The recommendation is decision 1. Decisions 2 to 21 are choices this note makes by itself, and
each is stated here so it can be changed before anything is built. Each says what the note
recommends.

1. **Build the whole-ledger halt as described, with no scoped halt.** Recommended. See
   "Recommendation".
2. **A halt needs a principal.** Recommended: the Sink and the Delete are refused
   (`Denied`, naming the missing principal) when the capability carries none. Root and a host
   with no principals carry none, and then nobody is recorded (`src/attribution.rs:120-123`).
   The two sibling notes (PR 171, PR 172) require a principal for their own writes.
3. **History lives on new `HaltEvent` nodes read at `halt:history`.** The item asked for "the
   item history the ledger already keeps". A halt is not an item, and an item's history is
   read at `item:{id}:history`. Recommended: new nodes, written with the same attribution
   machinery, so the wording matches.
4. **A halt refuses first claims, takeovers, the dispatcher's override, and a join that would
   claim.** Recommended. PR 171's drain allows takeovers and the override; this note refuses
   them, because a halt is the stop of everything. See "Agreement with the sibling notes".
5. **Clearing is under the same grant as setting.** Recommended: one `halt:{ledger}`.
6. **A halt never expires.** Recommended: no timer. The doctor shows its age as a fact
   (open question 3).
7. **The reason is required to set and optional to clear, and is bounded.** Recommended: one
   line, trimmed, 1 to 200 characters; a newline or a longer text is `InvalidArgument`,
   because the reason is spliced into one-line faces.
8. **The halted `next` shape.** Recommended: every ready item moves to `excluded`, as in
   "`next`", with its cost stated there. The alternative is a count for `halted` plus only the
   items excluded for their own reasons. Choose before building.
9. **A second halt writes nothing and loses its reason.** Recommended. A Sink learns which
   happened from the answer's `outcome` (`halted` or `already-halted`) in JSON and from its
   first words in plain (see "Arguments and answers").
10. **A clear without `halt=` clears whatever stands.** Recommended; `halt=` is optional.
11. **The reason and the principal are shown to every reader of the ledger and in every
    refusal, and `ledgers` flags a halted ledger to a reader of other ledgers.** Recommended
    for the reason and principal. The flag on `ledgers` shows that a ledger the reader may not
    read is halted: decide whether the flag appears only for ledgers the caller can read.
    Recommended: only those.
12. **Which gonk rung carries `halt:`.** Recommended: its own rung above `write` and below
    `delete`, so granting `write` never grants a halt.
13. **Per ledger only.** Recommended: no "halt them all". An operator halts each ledger.
14. **Offers are withdrawn, not frozen.** Recommended (see "The claim queue").
15. **The names.** `…:halt`, `…:halt:history`, `urn:cap:ledger:halt:{ledger}`, and the seven
    terms (`ledger:HaltEvent`, `ledger:onHalt`, `ledger:haltSeq`, `ledger:haltedSince`,
    `ledger:haltReason`, `ledger:haltPrincipal`, `ledger:haltAction`).
16. **Waking a sleeping lane after a clear.** Recommended: cap an idle lane's sleep at `poll`
    while its last answer was halted. The alternative, parking on the transition feed, needs a
    feed entry that names no item (open question 2).
17. **What a peer over a mount or a layer sees.** A mount forwards the request to the host
    that owns the store, and that host enforces the halt, so a peer on a mount is refused as
    any caller is. A layer mirror does not read `next`: see path 1 in "Paths a halt does not
    cover by itself". A peer on an older host sees `NotFound` for `halt`.
18. **The version.** Recommended: a **patch** (0.27.5 or later), not a minor release. The
    change is additive, and under 0.x an additive change is a patch: 0.26.4 shipped `wait`,
    `offers`, `transition` and three reserved names as a patch. gonk pins `"0.27.2"`, a ceiling
    below 0.28.0, so a minor release would also lock gonk out until it re-pins.
19. **One spelling for "proceed anyway, recorded".** The three notes use `force=true`
    (PR 171), `override=<reason>` (PR 172's family) and `despite=halt` (this note's open
    question). Recommended: this note has no bypass, and the three notes agree on one
    spelling, `override=<reason>`, for the cases that have one. A halt does not honor it.
20. **A state move into work while halted** (path 7). Recommended: allowed, and the note
    says so. The alternative refuses a move into a state that starts work.
21. **Checks before building.** Check `urn:iki:ledger:ledgers` on the live hosts for a ledger
    named `halt` before reserving the name (PR 171 asks the same of `run`). Measure the new
    guard clause on the `tests/claim_*` timings before merging (PR 171 asks the same of its
    clause).

## The claim, checked

Operators who run several unattended agents against one ledger need to stop them all at once.
Today each lane has to follow a convention, and the ledger itself enforces nothing. On `main`
(`fc3daa4`, 0.27.4) this holds:

- **The ledger has no halt.** `src/` has no halt, pause or freeze state. The guarded update that
  takes a claim (`claim_update` in `src/endpoints.rs`) checks four things: the item is open, the
  epoch fence, the holder, and the claim queue's offer clause (`wait::claim_clause`). It never
  checks the ledger. `next` (`src/select.rs`) leaves an item out only for reasons the item
  itself carries: claimed, lease expired, awaiting the dispatcher, offered, deferred, or blocked.
- **The stop the starter has is local.** `ikigai-gonk-starter`'s `tools/worker.py` (at
  `a88a3c2`) stops a loop between items when its own stop file exists, or the stop file shared
  by every loop of one checkout (`WorkerConfig.stop_files`). That stops the loops of one
  machine's checkout. It does not stop another machine, another tool, or a script that calls
  `claim` directly. It leaves no record of who stopped them or why.

So the premise of the item is right. What follows is the design.

## Summary

- One resource per ledger: **`urn:iki:ledger:{ledger}:halt`**. Its Source says whether the
  ledger is halted. A Sink with a reason halts the ledger. A Delete clears the halt.
  **`urn:iki:ledger:{ledger}:halt:history`** lists every halt and clear, oldest first.
- One new grant, **`urn:cap:ledger:halt:{ledger}`**. It is not covered by `write:{ledger}` or
  `close:{ledger}`. Reading the halt needs `read:{ledger}`.
- While a ledger is halted, a **new claim**, a **takeover**, and a **join that would claim at
  once** are refused with `Conflict`, and the refusal names the halt. The update's own guard
  enforces this, not only the read before it.
- **Claims already held run on.** Renewals, releases, hand-backs, fenced writes, lapse records
  and the dispatcher's release all work as before, and a lease means what it meant.
- **`next` offers nothing.** It starts its answer with a line that says the ledger is halted,
  since when, by whom and why. Every item it would have ranked is excluded with
  `why: "halted"`.
- **The whole ledger only.** A halt scoped to a label or a worker group is not proposed. The
  resource names leave room for one later (see "Narrower halts").

## The resource

```text
urn:iki:ledger:{ledger}:halt           Source Sink Delete  is it halted / halt it / clear it
urn:iki:ledger:{ledger}:halt:history   Source              every halt and clear, oldest first
```

The names follow this crate's rules: singular, the type first, and keyed partitions after it,
as in `wait:item:{id}` and `item:{id}:history`. In the default ledger the bare forms are
`urn:iki:ledger:halt` and `urn:iki:ledger:halt:history`.

### Source: is it halted

The source needs `read:{ledger}`, which every worker already holds, because a worker has to be
able to see why it is not being given work. It is `.cacheable()` and depends on the same store
write dependencies as every other read.

The plain face is one sentence, in words:

```text
acme is halted (halt 3) since 2026-12-06T17:45:05.000Z, by urn:iki:principal:ops (verified): rotating the deploy key
acme is not halted. Halt 3 was cleared at 2026-12-06T18:02:11.000Z by urn:iki:principal:ops (verified): key rotated
acme has never been halted
```

The JSON face is `{schema, ledger, halted, halt, since, by, author, reason, cleared}`.
`halted` is a boolean. `halt` is the halt's number. `cleared` is present only when the
ledger is not halted, and describes the last clear. Turtle is the node itself.

### Sink: halt the ledger

`sink urn:iki:ledger:acme:halt` takes the reason as content. The content is required and
must not be empty. An empty reason is refused as `InvalidArgument`, because the reason is
what the agents and the Dashboard show. The sink needs `halt:{ledger}`.

- **On a ledger that is not halted,** it writes the halt and a `halted` event in one update.
  It answers:
  `acme is halted (halt 3): new claims and takeovers are refused until it is cleared. 2 claims already held run on; their holders may renew, release and hand them back.`
- **On a ledger that is already halted,** it writes nothing and answers with outcome
  `already-halted`. It is not an error, because the state the operator asked for holds. This
  matches a keyed append's `existing`. The answer names the halt that stands
  (`acme was already halted (halt 3) since … by …: …; nothing was written`). The first
  halt's who and why stay on record. A second operator who wants their own reason recorded
  posts it as a comment, or clears the halt and sets a new one.

### Delete: clear the halt

`delete urn:iki:ledger:acme:halt reason=… halt=3` needs `halt:{ledger}`.

- The reason is optional, and the history records it when given. It is an inline `reason=`
  argument, and the Delete also declares `content`, so a batch's piped stdin reaches it as
  the claim's Delete does for a release note. The engine hands a Delete that declares
  `content` its trailing value and the batch's stdin (`ikigai-engine` 0.8.0,
  `crates/ikigai-engine/src/engine.rs`, `write_request` at 2075 and `delete_takes_content` at
  3418; ledger #1230). An earlier draft said the cli passes no content to a Delete. That is
  wrong for a Delete that declares it.
- **Who is recorded on a clear depends on the capability.** `Attribution::committer` records
  the committer only when the capability carries a principal, and nobody when it does not
  (`src/attribution.rs:120-123`). Root, and any host that mints no principals, carries none.
  Then the event has no committer and no author, and its plain line says `by nobody recorded`
  rather than naming someone. A halt with no record of who set it is the failure the item set
  out to fix, so **decision 2** puts "a halt needs a principal" to the owner. The two sibling
  notes (PR 171 and PR 172) require one.
- `halt=` is an optional compare-and-set, like a claim's `epoch=`. With it, the clear goes
  through only while that halt stands. Otherwise it is refused as `Conflict`, naming the
  halt that stands now:
  `acme is halted by halt 4, not halt 3, so nothing was cleared: halt 4 was set at … by …: …`.
  This keeps an operator who read the state a minute ago from clearing a newer halt that
  someone set since.
- On a ledger that is not halted, the delete writes nothing and answers `not-halted`.
- It answers:
  `acme is no longer halted (halt 3 cleared): claims are taken again. 1 item is offered to a waiter first.`
  The second sentence is there only when waiting places exist (see "The claim queue").

### In RDF

The halt is a node in the ledger's own graph, with the resource's IRI as its subject. This is
how items are stored, and it is how `…:{ledger}:counter` and the transition feed's head are
stored.

```turtle
<urn:iki:ledger:acme:halt> ledger:haltSeq 3 ;            # the number of the latest halt
    ledger:haltedSince "2026-12-06T17:45:05.000Z"^^xsd:dateTime ;   # present only while halted
    ledger:haltReason "rotating the deploy key" ;               # present only while halted
    ledger:haltPrincipal <urn:iki:principal:ops> .              # present only while halted
```

`ledger:haltedSince` is what the guard tests. `ledger:haltSeq` only goes up, like the claim
epoch. A clear deletes the three "while halted" triples and keeps the number.

Each halt and each clear also writes an **event node**,
`urn:iki:ledger:acme:halt:event:seq:{n}`, where `n` counts events (one per halt and one per
clear, in order), after the crate's own `transition:seq:{n}`. It has the class `ledger:HaltEvent`,
`ledger:onHalt` pointing at the halt node, `ledger:haltSeq` (the halt's number), `ledger:haltAction` (`halted` or
`cleared`), `ledger:haltReason` when one was given, `dcterms:created` from the kernel clock,
and the committer and author terms that `Attribution::committer` writes on an item's events.
Who and why are recorded with the same machinery and the same verified, claimed-by-a-delegate
or claimed wording as an item's history, and only when the capability carries a principal (see
"Delete: clear the halt" and decision 2). The events are not on an item, because a halt is not
an item. That is the point of the design: the convention item failed precisely because
anything with `write:` could edit it, close it, or simply not read it.

### History

`…:halt:history` needs `read:{ledger}` and lists the events in `haltSeq` order. Its plain face
has the shape of an item's history:

```text
acme: 2 halt events
2026-12-06T17:45:05.000Z  halted (halt 3): rotating the deploy key  by urn:iki:principal:ops (verified)
2026-12-06T18:02:11.000Z  cleared (halt 3): key rotated  by urn:iki:principal:ops (verified)
```

When there are none, it says so in a sentence: `acme has no recorded halts`.

## The grant

`urn:cap:ledger:halt:{ledger}`, and the declared family `urn:cap:ledger:halt:*`. Like
`delete:` and `purge:`, it gets a `Need::Halt` of its own with no `covered_by`:

- **`write:{ledger}` does not cover it.** The point of a halt is that it outranks the agents.
  Every worker that files follow-ups holds `write:` or the published worker grant. A halt that
  a worker could clear is the same convention as before.
- **`close:{ledger}` (the dispatcher's grant) does not cover it either.** A dispatcher routes
  work, and an operator stops it. A host that wants its dispatcher able to halt grants both.
- The name goes last, as every ledger grant does. `halt:` is not a prefix of any existing
  family (`read`, `write`, `claim`, `comment`, `close`, `about`, `alias`, `session`,
  `summaries`, `link-in`, `delete`, `purge`). No existing family is a prefix of `halt:` either,
  except `urn:cap:ledger:*`. That is not "root's": it is the floor that `claim`, `comment`,
  `close`, `reopen` and `item:{id}:about` declare, which any ledger grant satisfies
  (`src/endpoints.rs:208-215`). `halt:` declares its own floor, `urn:cap:ledger:halt:*`, so
  it is never covered by that one.
- gonk has no "operator grant" for a ledger. Its ledger authority is a ladder: read, audit,
  worker, write, delete, purge (`src/grants.rs:41-63` in ikigai-gonk, as read by the review of
  this note; that checkout is not read here). Which rung carries `halt:{ledger}` is
  **decision 12**. The published worker grant must not carry it.

The halt write goes through the store's narrow graph-update door on the ledger's graph, so
the caller also needs the store write grant it already needs for any ledger write.

## What a halt refuses, and what it does not

The rule: **a halt refuses everything that grants a new claim, and nothing else.** A claim
already held is authority over work in flight. Revoking it would break the fencing promise:
a holder whose renewal suddenly fails stops mid-side-effect, without the epoch having moved to
anyone else.

| Request while halted | Answer |
|---|---|
| `sink …:claim item=` (a first claim) | `Conflict`, names the halt |
| `sink …:claim takeover=true from=` | `Conflict`, names the halt. A takeover grants a new epoch. |
| A claim under `close:` or `write:` (the dispatcher's override of an offer) | `Conflict`, names the halt. There is no override (see "Open questions"). |
| `sink …:wait:item:{id}` on a free item nobody is offered (claims at once) | `Conflict`, names the halt; the place is **not** taken either, so the lane retries the whole join after the clear |
| `sink …:wait:item:{id}` on a held item (join or renew a place) | Allowed. A place grants no authority. |
| `sink …:claim renew=true` | Allowed, including an expired lease that is still held |
| `delete …:claim`, hand-back comment, fenced writes with `epoch=` | Allowed |
| `append`, `comment`, `close`, `reopen`, `label`, `link`, `defer`, edits | Allowed. A halt stops taking work, not writing to the ledger. |
| `lapse`, `stalled`, the doctor | Unchanged. A lease that runs out during a halt is lapsed and reported as usual. After the clear, it is taken over as usual. |

### The refusal

It is `Conflict`, not `Unavailable` and not `Denied`. The request is well formed and the
caller may make it; the ledger's state does not permit it, and no retry changes that until
someone clears the halt. That is the same reasoning the existing claim refusals give. It is
a short paragraph of three sentences. The first names the item, the halt, who set it, when and
why, and what was not done; the second says what still works; the third says what to do
instead:

```text
acme is halted (halt 3, since 2026-12-06T17:45:05.000Z, by urn:iki:principal:ops: rotating the deploy key), so acme#12 was not claimed. Claims already held run on. Clearing it takes `delete urn:iki:ledger:acme:halt` under urn:cap:ledger:halt:acme.
```

A takeover says `was not taken over from worker-2`. A join that would have claimed says
`was not claimed, and no place was taken`.

### Enforced by the guard, not only by the read

Like the offer clause, the halt check has a cheap half and a binding half:

1. **The cheap half.** Before writing, the claim endpoint reads the halt node (one more triple
   pattern on a read it already makes) and refuses without writing. A no-op update still cuts
   every cached read.
2. **The binding half.** `claim_update`'s `WHERE` gains one clause,
   `FILTER NOT EXISTS { <{ledger}:halt> ledger:haltedSince ?h }`, beside the closed and offer
   clauses. `claim_update` also serves renewals and a holder's plain re-claim
   (`src/endpoints.rs:6458`, `:6465`, `:6881`), so the clause is **not** unconditional. It
   follows the guard:
   - `Guard::ExpiredFrom` (a takeover, a new epoch): the clause applies.
   - `Guard::FreeOrMine` (a plain claim): the clause applies only when the item has no
     holder. A holder's plain re-claim, which renews today (`README.md:1659`), carries the
     clause as `FILTER(NOT EXISTS { halt } || EXISTS { <item> ledger:claimedBy <holder> })`
     and is allowed. Path 2 in "Paths a halt does not cover by itself" says so.
   - `Guard::Mine` (`renew=true`): no clause. It cannot take a free item. A halt that lands between the read and the write empties the update. The
   post-write check that already exists ("`after.claimed_by` is not this holder") then reads
   the halt and returns the halt refusal, not a misleading "was claimed by someone who has
   since released it".

The guard is on the claim update, so every path that writes `ledger:claimedBy` goes through
it: the claim endpoint and the queue's join-and-claim. That is the list of writers in `src/`
today (`grep CLAIMED_BY`). The importer records claims only as history events, and the lapse
sweep writes no claim. Test 13 covers each of them (see "Tests").

### `next`

While halted, `next` ranks nothing, under every policy and every filter. It does not refuse,
because "the ledger is halted" is an answer, not an error. A lane that treats a refusal from
`next` as a fault would page someone, while the operator meant it to sit quietly.

- **Plain.** A first line in words, then the usual empty answer with its exclusions:

  ```text
  acme is halted (halt 3) since 2026-12-06T17:45:05.000Z, by urn:iki:principal:ops: rotating the deploy key. Nothing is offered until it is cleared.
  nothing is ready (5 open items excluded: acme#3 the ledger is halted; acme#7 claimed by worker-1; …)
  policy: priority-then-age
  ```

- **JSON.** `ranking: []` and `ready: 0`. Each item that would have been ranked moves to
  `excluded` with `why: "halted"` and `reason: "the ledger is halted"`. Items excluded for
  their own reason keep that reason, so a viewer can still tell which items are claimed. A new
  optional field, `halted: {halt, since, by, author, reason}`, is absent when the ledger is not
  halted, following `blocked_elsewhere` (0.17.0), so every earlier document reads as before.
- **Turtle.** The selection gains `ledger:haltedBy <urn:iki:ledger:acme:halt>`. The halted
  exclusions are `ledger:Exclusion` nodes like the others, with the `ledger:reason` `the ledger
  is halted`.
- **Cache.** The halt is written through the store's graph-update door like everything else,
  so the write cuts the dependencies `next` already depends on. Setting or clearing a halt changes
  the next `next` at once. `valid_until` does not change.
- **Cost.** The selection reads one more triple. The readiness work of ledger #4761 is not
  touched. While halted, the ranking step can be skipped, but the ready set is still
  computed, and then **every ready item moves into `excluded`**. `limit` is applied after
  ranking and does not bound `excluded` (`src/select.rs:447`), and the JSON face renders each
  excluded item whole (`src/select.rs:207-209`). A halted answer on a ledger with 2,000 ready
  items is as large as 2,000 whole items, on every poll of every lane. That is the cost.
  **Decision 8** offers the alternative: while halted, `excluded` carries a count for
  `halted` and the items excluded for their own reasons, not one entry per ready item.

`items`, `count`, `stalled` and the item lines do not change. A halt is a ledger fact, not an
item fact. `ledgers` gains `halted: true` on a halted ledger's summary, for the tools that do
read it (decision 11 asks whether it should: it shows a halt to a reader of other ledgers).

### The claim queue

A queued hand-off is a claim. A halt therefore pauses the queue without spending anyone's
place:

- **Setting a halt withdraws every standing offer** in the same update. It deletes
  `ledger:offeredTo`, `ledger:offerExpires` and `ledger:offerAfterEpoch`, and records no
  ended-to. The waiters keep their places. Without this, an offer would run out during the
  halt, pass to the next waiter, and remove the head from the queue (the rule built in 0.26.4)
  for something the head could not do anything about.
- **A release during a halt makes no offer.** The release's offer clause gains the same
  `FILTER NOT EXISTS` as the claim.
- **The `offers` sweep does nothing while halted.** It neither passes nor makes offers.
- **Places still lapse.** A waiter that stops renewing during a halt leaves, as at any time. A
  place grants no authority, so dropping it takes nothing from anyone.
- **After the clear,** each free item with live waiters is in the state `Queue::unsettled`
  already handles (waiters and no offer). The first claim, join, leave or `offers` sweep
  settles it, and offers the item to the head of the queue, not to whoever asks first. The
  clear's own update writes nothing to the queue. Its answer says how many items will be
  offered first, so the operator knows that the first claims after the clear are not open to
  everyone.

## Paths a halt does not cover by itself

The guard in `claim_update` covers the writers of `ledger:claimedBy`. These seven paths reach
work some other way. Each says what it does under a halt, and the test that pins it.

| # | Path | Under a halt | Test |
|---|---|---|---|
| 1 | gonk's layer mirror offers every open, unclaimed item to its peers without reading `next`, and "never reverses a take" (`src/mirror.rs` header, ikigai-gonk, as read by the review) | **Not covered.** A peer takes the offer, the mirror's claim is refused by the ledger, and the peer works an item the ledger refused to claim. The ledger cannot fix it. gonk's build item makes the mirror read the halt and offer nothing while halted | gonk: `the_mirror_offers_nothing_while_halted`. Here: `a_claim_from_a_mirror_is_refused_while_halted` |
| 2 | A holder's plain re-claim with no `renew=true` renews today (`README.md:1659`) | **Allowed.** It takes nothing new. The clause on `Guard::FreeOrMine` applies only to a free item (see "Enforced by the guard") | `a_plain_reclaim_by_the_holder_renews_while_halted` |
| 3 | A join: any `Conflict` from the inner claim falls through and takes a place (`src/endpoints/wait.rs:1019-1028`), the opposite of "no place is taken" | **Refused, and no place taken.** The join reads the halt first. If the inner claim's `Conflict` is the halt's, the join returns it and does not fall through | `a_join_during_a_halt_takes_no_place` |
| 4 | `settle` runs from a leave, from a join's own batch, and before the claim's guard, not only from the release and the sweep. A leave during a halt can write an offer, which then runs out, and after the clear the head is removed: the harm "The claim queue" set out to prevent | **`settle` makes and passes no offer while halted.** It carries the same `FILTER NOT EXISTS` clause as the release | `a_leave_during_a_halt_writes_no_offer` (then clear, and the head is still first) |
| 5 | `Queue::effective` synthesizes an offer on any free item with waiters (`src/endpoints/wait.rs:499-521`), so `next` and the queue's read show `why: "offered"` during a halt, against "withdrawn" | **`effective` returns none while halted**, so the item shows as halted, not offered | `a_halted_ledger_shows_no_offer` on `next` and on the queue's read |
| 6 | gonk's kata sync sinks `claim` (`src/kata.rs:635`): a `Conflict` fails its run | **Not covered.** gonk's build item makes the sync read the halt and pause, and not fail. The refusal's first words are stable (`{ledger} is halted (halt {n}`) so a sink can tell it from a lost race | gonk: `kata_sync_pauses_on_a_halt` |
| 7 | The lifecycle state compare-and-set (`…:item:{id}:state`, under `write:`) moves an item in flight with no claim | **Allowed, stated.** It moves an item that is already someone's work, and takes no claim. **Decision 20:** refuse a move into a state that starts work. Recommended: no, and say so | `a_state_move_is_allowed_while_halted` |

Four more facts, each in one sentence:

- A lease that runs out during a halt is takeable by nobody until the clear.
- A claim that commits before the halt stands, and its holder renews and hands back.
- `next waiter=` answers the same halted answer: nothing is ready, and the halt's line first.
- The store token every worker holds is raw quad authority where the store's door is open
  (`README.md:2774-2783`), so the `halt:` grant outranks the agents only behind a door rule,
  such as gonk's.

## Agreement with the sibling notes

- **PR 171 (a run as a resource).** Its drain allows takeovers and the dispatcher's override;
  this note refuses them while halted (decision 4). The two differ on purpose: a drain is
  the orderly stop of one run, a halt is the stop of everything. Its text says "the halt
  refuses first claims". It needs to say "first claims, takeovers, the override and joins that
  claim". It composes the halt into `run:id:{id}`; that reads this note's halt source.
- **PR 172 (a declared close condition).** No guard collision: it adds a condition to close
  and to readiness. Its readiness reads and the halted `next` meet in one place, the exclusion
  list: a halted answer keeps the reasons the readiness work gives.
- **The three spellings** (decision 19) and **the two pre-checks** (decision 20).

## Narrower halts: by label, or by worker group

**Not proposed.** It is technically possible: the guard clause becomes "no halt whose scope
matches one of this item's labels". It costs more than it buys, for three reasons.

1. **A label is editable by the agents being halted.** Anyone with `write:` can remove
   `repo:x` from an item and claim it. A halt scoped to a label is a convention again, just one
   level down. Making a halt scope safe would mean freezing labels on matching items for the
   halt's lifetime, which is a much larger change.
2. **A worker group is not a ledger concept.** The ledger knows a holder label (free text) and
   a principal (from a capability). Groups live in the starter's config and gonk's routing.
   Halting a group of workers is already what the starter's stop files do, or revoking that
   group's grant, and that is the right layer.
3. **Several halts at once multiply everything.** Each `next` exclusion needs a reason per
   item, the history needs a key per scope, a clear needs a target, and an operator has to
   reason about overlapping halts while something is going wrong. That is the worst time to do
   it.

When a narrower stop is really needed, the narrower unit already exists: **a ledger.**
Operators who want to stop one repository's agents independently put that repository's work
on its own ledger, and every ledger has its own halt and its own grant.

The names leave a path open if this is wrong. A later scoped halt would be another keyed
partition, `…:{ledger}:halt:label:{label}`, with its own history. The whole-ledger
`…:{ledger}:halt` would keep its meaning, and the guard clause would grow a `UNION`. Nothing
here would need to be renamed.

## How gonk and the starter show it

These belong to their repositories. This note says what the ledger gives them.

### gonk's Dashboard

- **The Ledgers tab.** A halted ledger's chart has a sentence above it, read from the
  halt source for each ledger the Dashboard shows. The Dashboard does not read `ledgers`: its
  list comes from its config and scopes (`src/web.rs:717-742` in ikigai-gonk), and it reads
  `counts`. So the flag on `ledgers` serves other readers, and the Dashboard adds one cheap,
  cacheable halt read per shown ledger:
  `acme is halted since 17:45 UTC by ops: rotating the deploy key. No agent takes new work; 2
  claims already held run on.`
  It is text, not only a color or an icon. It goes in the page's existing polite live sentence
  when it changes on a poll, so a screen reader user hears a halt and a clear.
- **The control.** A viewer whose grant includes `halt:{ledger}` sees a `Halt this ledger`
  form with a required reason field, and on a halted ledger a `Clear the halt` form that sends
  `halt=` with the number it showed. The form follows the Cache and System tabs' rule: offered
  only to a grant that holds it, and refused with `403` otherwise (`Tab::capability`).
- **The Agents tab.** It has no per-lane status word to replace. The build adds one line above
  the lanes on a halted ledger, `acme is halted: lanes take no new items`, and leaves each
  lane's own row as it is. Lanes still holding claims show those claims as usual.
- **The Stalled tab.** Unchanged. A lease that runs out during a halt is still stalled, and
  the operator still decides what to do about it.

### The starter's worker loop (`tools/worker.py`)

- **`candidates`** reads `halted` from the `next` JSON it already requests. When it is present,
  the loop takes nothing and logs **once per halt number**, not once per poll:
  `halted: acme is halted (halt 3) by ops since 17:45:05.000Z: rotating the deploy key; taking no
  new items until it is cleared`.
- **`saw_ranking`** includes the halt number in what it compares. A clear then counts as a
  change and resets the idle backoff to `poll`. That does **not** wake a sleeping lane: the
  loop sleeps its whole `idle_wait()` after `run_once` (`tools/worker.py`), up to `poll_max`
  (5 minutes), in the old starter and the new alike. A lane that went idle on a long halt can
  therefore sit for up to `poll_max` after the clear. **Decision 16** is whether to design a
  wake (a lane that sleeps on a halted answer sleeps no longer than `poll`, or parks on the
  transition feed). The default is to say it, and cap the sleep at `poll` while a halt
  stands.
- **Items in flight continue.** The heartbeat's renewals and the hand-back are allowed, so
  `run` needs no change for them. The stop files stay. They stop this machine's loops, and the
  halt stops every claimant of the ledger.
- **A claim refused by a halt** that lands between `next` and `claim` is a `Conflict`. The
  loop already handles that case as a lost race and moves to the next candidate. The next
  candidate is refused too, so the loop should treat a `Conflict` whose text names the ledger
  as halted as "stop this pass". That is cosmetic, because the loop only wastes a few refused
  claims otherwise.

## Upgrade from older versions

- **`halt` becomes a reserved ledger name**, as `wait`, `offers` and `transition` did. A
  ledger named `halt` cannot be reached by name after the upgrade, because
  `urn:iki:ledger:halt:history` would name the default ledger's halt history. Rename such a
  ledger before upgrading. The CHANGELOG entry says so first.
- **Additive, so a patch release** (decision 18). A store written by an older release has no
  halt node and loads as never halted. Nothing changes until someone halts. A fixture per
  older tag (0.26.4, 0.27.0, 0.27.2, 0.27.4) is loaded by `a_store_from_an_older_tag_loads_as_never_halted`.
- **An older gonk binary on the same store silently un-halts.** gonk links the ledger crate,
  so a gonk binary built against an older ledger serves claims without the halt guard on the
  store a newer host halted. Upgrade every binary that links the ledger before the first
  halt. The CHANGELOG says so, and the halt's own answer says how many binaries serve the
  store only if the host can tell (it cannot, so the CHANGELOG is the warning).
- **Downgrade, then upgrade again.** After a downgrade the halt triples stay in the graph and
  the older release ignores them (claims go through). After the re-upgrade the halt stands
  again, as it was, with its number and reason. The operator checks `halt` after an upgrade.
  `a_halt_survives_a_downgrade_and_a_reupgrade` loads a halted dump through a build without
  the guard (a test-only build flag) and then through the real one.
- **A ledger named `halt`.** It is found with `urn:iki:ledger:ledgers` on each host before the
  upgrade (decision 21). It is renamed by the existing ledger rename path (the CHANGELOG
  names it). At startup, a host that finds a ledger named `halt` logs a refusal naming it
  and still starts; it does not serve that ledger's resources by name, as `wait` and `offers`
  did. `halt_is_a_reserved_ledger_name` pins the refusal.
- **An older client meeting a halted ledger.**
  - Reading `next` as JSON, it sees an empty `ranking` and goes idle. That is the desired
    behavior with no code change. It ignores the `halted` field it does not know, which serde
    and Python's `dict.get` both do. It may see an exclusion `why` it does not know
    (`halted`). `docs/plain-face-consumers.md` does not audit `why`, and a consumer does match
    on it: the starter's `tools/gonk.py` tests `entry.get("why") == "blocked"` (as found by the
    review of this note). That code ignores a value it does not know, so the conclusion
    stands (an unknown `why` is skipped), but it rests on that read, not on the audit. The
    build item audits every `why` match first.
  - Reading `next` as plain text, it shows the new first line, which a person reads.
  - Claiming without `next`, it gets a `Conflict` whose sentence names the halt. The current
    starter treats this as a lost race and goes on, refusal by refusal, until its candidates
    run out. That is noisy but safe: nothing is claimed.
  - Renewing, releasing and handing back work as before, so an older lane mid-item finishes
    normally.
- **A newer client meeting an older ledger.** `…:halt` answers `NotFound` (the grammar does
  not match). gonk shows that this ledger cannot be halted until its host is upgraded, instead
  of offering a control that fails. The starter treats a missing `halted` field as not halted.
- **A downgrade ignores a halt.** An older release does not know `ledger:haltedSince`, so a
  ledger halted under the new release and served by the old one is not halted. Clear halts
  before downgrading. The CHANGELOG says so.
- **Grants.** Nobody holds `halt:{ledger}` after the upgrade until someone grants it. Root carries no
  principal, so under decision 2 root cannot halt until it carries one; without decision 2,
  root can halt from the first day and nobody is recorded. gonk's operator grant needs the new token added in its own release.

## Arguments and answers

| Resource | Verb | Argument | Class | Required |
|---|---|---|---|---|
| `halt` | Sink | `content` (the reason) | by value | yes |
| `halt` | Delete | `reason` | inline | no |
| `halt` | Delete | `content` (the reason, from a batch's stdin) | by value | no |
| `halt` | Delete | `halt` (the number that must stand) | inline | no |
| `halt:history` | Source | `limit`, `after` (as an item's history pages) | inline | no |

The faces of the answers:

- **Sink, plain.** `acme is halted (halt 3): …` when it wrote, `acme was already halted
  (halt 3) since …; nothing was written` when it did not. **JSON:** `{schema, ledger,
  outcome, halt, since, by, author, reason, held}` with `outcome` `halted` or
  `already-halted` and `held` the claims still held.
- **Delete, plain.** `acme is no longer halted (halt 3 cleared): …`, or `acme is not halted;
  nothing was cleared`. **JSON:** the same keys with `outcome` `cleared` or `not-halted`.
- **`halt:history`, plain.** The lines shown in "History". **JSON:** `{schema, ledger, total,
  events: [{n, halt, action, at, by, author, reason}], next}`, `next` the cursor or absent.
  Turtle: the event nodes.

## Tests to write

Each test names the edit it must fail on. A test that passes with that edit made proves
nothing.

| Test | Fails when this edit is made |
|---|---|
| 1 | `Need::Halt` gains `covered_by: write` |
| 3 | the clause is removed from `claim_update`'s first-claim path |
| 4 | the clause is removed from `Guard::ExpiredFrom` |
| 5 | the clause is applied to `Guard::Mine` |
| 6 | the post-write check stops reading the halt |
| 7 | `next` ranks items while halted |
| 12 | `settle` or `effective` ignores the halt |
| 13 | any one `claimedBy` writer loses the clause |
| 16 to 24 | see their own lines below |

Added tests:

16. `an_old_next_reader_reads_a_halted_answer`: the previous release's `NextDocument` type and
    the old starter's JSON read (a fixture) parse a halted answer, with the empty ranking.
    Fails when `halted` is made a required field or `ranking` is non-empty.
17. `a_halt_with_no_principal_is_refused`, for decision 2. Fails when the principal check is
    removed.
18. `a_plain_reclaim_by_the_holder_renews_while_halted`. Fails when the clause becomes
    unconditional on `FreeOrMine`.
19. `two_halts_racing_write_one`: barrier threads over 24 rounds, one halt event and one
    `already-halted`. Fails when the Sink's write is not guarded by "no halt stands".
20. `a_leave_or_a_join_during_a_halt_writes_no_offer_and_takes_no_place`. Fails when `settle`
    ignores the halt.
21. `a_reason_with_a_newline_or_over_the_bound_is_refused`. Fails when the bound is removed.
22. `ledgers_flags_a_halted_ledger_only_to_a_reader_of_it`. Fails when the flag is emitted
    for every ledger.
23. `halt_history_pages_in_order`, with `limit` and `after`. Fails when paging reorders.
24. `a_store_from_an_older_tag_loads_as_never_halted` and `a_halt_survives_a_downgrade_and_a_reupgrade`.


In `tests/ledger_halt.rs`, over the real kernel and store, as `tests/claim_queue.rs` does:

1. `a_halt_needs_its_own_grant`: `write:`, `close:` and `claim:` are each `Denied` on Sink and
   Delete, the refusal names `urn:cap:ledger:halt:{ledger}`, and `halt:` alone succeeds.
2. `a_halt_with_no_reason_is_refused_and_writes_nothing`.
3. `a_first_claim_on_a_halted_ledger_is_a_conflict_naming_the_halt`: checks the sentence's
   parts, and that the item is still free and its epoch unchanged.
4. `a_takeover_on_a_halted_ledger_is_refused`: an expired lease stays held by its holder.
5. `a_claim_already_held_renews_releases_and_hands_back_while_halted`: the epoch is unchanged,
   and a fenced write with the current epoch is accepted.
6. `the_guard_holds_against_a_halt_landing_between_read_and_write`: order the two writes
   without a hook, as `tests/claim_queue.rs:841-870` does: barrier threads, one claiming and
   one halting, over 24 rounds, asserting after each round that either the claim won and the
   halt then stands over a held item, or the claim was refused with the halt sentence. A
   single-threaded form calls the update's `WHERE` directly after the halt lands, with the
   cheap read stubbed by the item's state before it. The claim is refused with
   the halt sentence, not "claimed by someone who has since released it".
7. `next_on_a_halted_ledger_ranks_nothing_and_says_why`: plain, JSON and Turtle. Every item
   that would have been ready is `halted`, the other exclusions keep their own reasons, and the
   `halted` field is absent when not halted.
8. `setting_and_clearing_a_halt_changes_a_cached_next_at_once`.
9. `halt_and_clear_are_recorded_with_who_and_why`: the history in order, with verified and
   claimed attribution worded as on an item.
10. `a_second_halt_writes_nothing_and_keeps_the_first_reason`; `a_clear_of_an_unhalted_ledger_writes_nothing`.
11. `a_clear_naming_an_older_halt_is_a_conflict`.
12. `a_halt_withdraws_offers_and_keeps_places`; `a_release_during_a_halt_offers_nothing`;
    `after_a_clear_the_head_of_the_queue_is_offered_first`; `a_join_that_would_claim_is_refused_and_takes_no_place`.
13. `every_claim_path_is_refused_while_halted`: one case per path that writes
    `ledger:claimedBy` (a first claim, a takeover, the dispatcher's override, a join that
    claims at once). Its doc comment lists the writers found by `grep CLAIMED_BY src/`, so a
    reviewer adding a claim path knows to add a case here.
14. `a_store_from_an_older_tag_loads_as_never_halted` (see 24); `halt_is_a_reserved_ledger_name`.
15. The halt sentences go in `tests/faces.rs`'s exact-string checks, including singular and
    plural (`1 claim already held`, `2 claims already held`).

## Recommendation

**Build the whole-ledger halt as described,** in one patch release (decision 18):

1. The `halt` and `halt:history` resources, the `halt:` grant, the vocabulary terms
   (`ledger:HaltEvent`, `ledger:onHalt`, `ledger:haltSeq`, `ledger:haltedSince`,
   `ledger:haltReason`, `ledger:haltPrincipal`, `ledger:haltAction`), and `halt` reserved.
2. The guard clause in `claim_update` and in the release's offer clause, with the cheap read
   before each.
3. `next`'s halted answer, the `halted` field, and `ledgers`' flag.
4. The queue's pause: withdraw offers on halt, no offers or sweep while halted.

Then, in their own repositories: gonk's banner, control and agent status, and the starter's
`halted` handling and backoff reset.

**Do not build a scoped halt.** Splitting work across ledgers is the narrower stop, and it is
already enforced.

## Draft build items

Each stands alone: a worker reading only the item cannot read this note's history or the
ledger. File them only after the owner approves decision 1; this note files nothing.

1. **ikigai-ledger: the halt resources and grant.** Add `urn:iki:ledger:{ledger}:halt` (Source,
   Sink, Delete) and `…:halt:history` (Source) in `src/endpoints.rs` and a new
   `src/endpoints/halt.rs`; `Need::Halt` and `urn:cap:ledger:halt:{ledger}` with floor
   `urn:cap:ledger:halt:*`, covered by nothing; the seven vocabulary terms in `src/vocab.rs`;
   `halt` reserved. Tests 1, 2, 9, 10, 11, 17, 19, 21, 23 and the argument table. Version: a
   patch. `## Upgrade from older versions` in the CHANGELOG: the reserved name, the grant, an
   older gonk binary un-halting, and the downgrade.
2. **ikigai-ledger: the guard.** The clause in `claim_update` by guard kind, in the release's
   offer clause and in `settle`; `Queue::effective` returns none while halted; the join
   reads the halt first; the post-write check reads the halt. Tests 3 to 6, 12, 13, 18, 20
   and the claim-timing measurement. Version and upgrade section as in item 1.
3. **ikigai-ledger: `next` and `ledgers`.** The halted answer in `src/select.rs` and its three
   faces, `halted` on `ledgers`, `next waiter=`. Tests 7, 8, 16, 22 and 15 (exact strings).
   Version and upgrade section as in item 1.
4. **ikigai-gonk: Dashboard, grant rung, mirror and kata sync.** The halt line and control, a
   rung that carries `halt:`, the mirror offering nothing while halted
   (`src/mirror.rs`), the kata sync pausing (`src/kata.rs:635`). Its own tests, and its
   `## Upgrade from older versions`. Pin: gonk's ledger dependency moves to the release of
   item 1.
5. **ikigai-gonk-starter: the worker loop.** `candidates` reads `halted`, logs once per halt
   number, caps the idle sleep at `poll` while halted (decision 16), and `tools/gonk.py`
   tolerates the new `why`. Its tests and upgrade section.

## Open questions for the build

- **A bypass for the operator.** Should a caller holding both `halt:{ledger}` and
  `claim:{ledger}` be able to claim during a halt, to run one repair while every agent is
  stopped? The default here is no: the operator works without a claim, or clears the halt.
  Adding a bypass later would be additive (`despite=halt`, recorded on the claim event).
- **The transition feed.** Should a halt and a clear be feed entries (`halted`, `cleared`) so
  a follower wakes on a clear without polling `next`? Every feed entry today names an item, and
  followers may assume one, so the default is no. A lane already parked on the cut feed (README, "Waiting for
  a held item") hears the halt write as it hears any ledger write. Otherwise it sees the clear
  on its next poll.
- **The doctor.** Should a halt older than some bound be reported as a problem ("halted for 3
  days")? The default is to show it as a fact line and not judge it.
