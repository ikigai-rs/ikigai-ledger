# Design: a run as a resource

Status: **design only** (ledger #4755). Nothing here is built. Brian approved the spike as a
note on 2026-12-06. Building any of it needs his approval first. **Decided:** the six
recommendations, the halt's rule (it refuses everything that grants a new claim, and nothing
else) and gonk's page names. **Open:** the four open questions, and the two entries under
"Choices for the owner": an import dated inside an ended run's interval, which the promise lists
as open; and the two revision terms on a membership that the score's counts and the promise rest
on (no count needs a snapshot). Written against `main` at `fc3daa4` (crate 0.27.4), gonk at
[`61a67d3`](https://github.com/ikigai-rs/ikigai-gonk/tree/61a67d3edf22da6a0d251ede5057ea138594d996)
and the starter at
[`a88a3c2`](https://github.com/ikigai-rs/ikigai-gonk-starter/tree/a88a3c27e4a7cd2074acc2adb436295d8f9d6dc5).

## The claim, checked

The item says that nothing in the ledger groups items into a run. It says a run's definition
lives in a file outside the ledger, and that each tool works out a run's score from history by
hand, in its own way. All three hold on `main`, with two corrections that shape the design.

- **Nothing groups items into a run.** `src/vocabulary.ttl` has no class for a group of items
  worked together. The nearest things are a label (data, not a boundary, see "Ledgers: a name,
  not a tag" in the README), a `parent` link (one goal and its arcs, not dated), and a session
  summary (one agent on one hand-back).
- **The run's definition is outside the ledger.** The limits of a run live in each worker
  machine's `.gonk/worker.toml` (starter `worker/worker.sample.toml`): `budget = "45m"` of wall
  clock per item, `lease`, `poll`, and `[usage] threshold` against the plan's weekly limit. How
  many agents run is set by how many loops someone started. The routing is a dispatch
  *comment*, `Dispatch: worker:<name> agent:<agent> repo:<repo>`, parsed from its text by
  starter `tools/gonk.py` (`parse_dispatch`). The ledger stores none of it as a fact.
- **The score is worked out by hand.** gonk's Agents tab answers per-holder questions in a
  time window (`src/questions/*.rq`, for example `median-claim-to-handback.rq`). It does not
  answer per run, because it has no run to ask about. Each other tool picks its own window and
  its own item set.

The corrections:

1. **Claim refusals are not in the history.** A refused claim writes nothing. It allocates no
   revision, and a claim that loses its race writes no claim event (README, "Who worked on it"
   and "Commit order"; `tests/claim_cas.rs`). So a score composed from history **cannot count
   refusals**. Only the kernel's tracer (`ikigai-log`) sees them. Making a refusal write would
   turn every poll into a write: the fair-queue spike measured 923 refusals in an 8-hour,
   4-lane run (`docs/design/fair-claim-queue.md`). This design does not record them. It says
   so on the score, and the claim queue already brings refusals to zero for lanes that wait.
2. **A re-dispatch is not typed.** A re-dispatch is a second `Dispatch:` comment, which is
   text. The history does type the parts that matter, though: a rejected hand-back
   (`ledger:rejects`) followed by a new `ledger:ClaimEvent` on the same item. The score counts
   *that*, and it never parses comment text.

## Run: a resource of its own, not an item

A run is a **`ledger:Run`, a resource of its own**, in the ledger's graph. It is **not** an
item of a special level.

Why not an item:

- **An item is work, and every work question would have to leave runs out.** Items are listed
  by `items`, counted by `count` and `counts`, offered by `next`, checked by the doctor, and
  claimable. A run item would need `FILTER NOT EXISTS { ?i a ledger:Run }` in each of those
  queries, including the cold listing query that ledger #4730 to #4734 just made cheaper. If one
  query forgot the filter, a run would turn up as ready work or as a daily count.
- **A run's states are not an item's.** A run is planned, running, draining or ended. A claim
  on a run means nothing, and a hand-back of a run means nothing.
- **What an item would give a run can be had by reference.** Comments, decisions and evidence
  are what an item offers that a run might want. A run carries an optional `about=` the item
  that plans it (the "plan item"), and the discussion lives there. Nothing is duplicated.

It lives in **one ledger**, for the same reason a `blocks` edge cannot cross one: being in a
run changes whether an item can be claimed (see "Draining"), so a run in ledger A that took in
items of ledger B would let a caller granted A stop work in B. Work spread over several ledgers
gets one run per ledger. Grouping those runs is left as an open question.

## Resource map

Names follow the starter's `docs/resource-design.md`: singular, the type first, each level a
**named key**. `run:id:{id}` and `run:item:{n}` are two ways of cutting the same set, so neither
collides with the other. The existing families stay as they are (`item:{id}`, `wait:item:{id}`).
`run` becomes a reserved ledger name.

| set | name | kind | how |
|---|---|---|---|
| every run in the ledger | `urn:iki:ledger:{ledger}:run` | composition | SPARQL over `ledger:Run`, newest first, paged like `sessions`. Source; Sink creates one |
| one run | `…:run:id:{id}` | **atom** + composition | stored: the definition below. Composed onto it: member counts, agents holding now against the limit, and the ledger's halt, if one is set, and for a draining run what the halt stops (see "Draining") |
| a run's state | `…:run:id:{id}:state` | **atom** | `planned` → `running` → `draining` → `ended`. A compare-and-set move, as an item's `state` is |
| a run's members | `…:run:id:{id}:item` | **atom** (membership) + alias | Sink joins (`item=12`), Delete leaves. Source is an alias of `items run={id}` |
| the runs an item is in | `…:run:item:{n}` | composition | every membership of that item, past and current, with its interval |
| a run's ready work | `next run={id}` | filter | `next`'s ready set, narrowed to current members, applied after blocking and leverage, as `labels=` and `drain=` are |
| a run's waiting items | `…:run:id:{id}:waiting` | alias | `next run={id}`'s exclusions and its ready set, grouped by why: ready and nobody holds it, awaiting the dispatcher, blocked, deferred, offered |
| a run's stalled items | `…:run:id:{id}:stalled` | alias + threshold | `stalled run={id}`, plus members held longer than the run's `stall` limit with no hand-back |
| a run's score | `…:run:id:{id}:score` | composition | stored SPARQL (`src/run/*.rq`) over the history inside each membership interval. Nothing is stored |
| a run's usage | `…:run:id:{id}:usage` | composition | the session summaries of members whose hand-back is inside an interval, whenever the summary was recorded, summed. Read from the session graph |
| a score question | `urn:iki:ledger:run:question:name:{name}` | resource | a question's SPARQL text, with `?run` written in, so gonk can link a number to the query that counted it, as the Agents tab does now |

The list `items`, `count` and `stalled` also take `run=` as a filter. That one filter is the
whole cost of the aliases.

### What is stored

The run node, `urn:iki:ledger:{ledger}:run:id:{id}` (a minted opaque id, as items have, and an
optional `key=` so a tool can create a run once):

- `rdfs:label`: its name, one line.
- `ledger:about`: optional, the plan item.
- `ledger:runState`: `planned`, `running`, `draining` or `ended`. Each move writes a
  `ledger:EditEvent` with `editKind run-state`, a committer and a revision, like every move.
- `ledger:startedAt` and `ledger:startedBy`, `ledger:drainedAt`, `ledger:endedAt` and
  `ledger:endedBy`, each from the kernel clock and the verified principal of the move. "Who
  started it" is the committer of the move to `running`, never an argument.
- **Lanes, declared**: `ledger:runLane`, zero or more routing label sets, for example
  `worker:pool agent:claude`. This says which workers are *meant* to work the run. The workers
  that *did* work it are composed from claim events and never stored.
- **Limits, declared**: `ledger:maxAgents` (an integer), `ledger:stallAfter` (a duration),
  `ledger:itemBudget` (wall clock per item, as the worker's `budget`), and `ledger:tokenBudget`
  (output plus input tokens across the run). A limit is a fact the ledger reports against.
  See "Limits" for which ones it enforces.

**A membership** is a node under the item, `{item}:run:{seq}`, so a delete or a purge of the
item takes it along, as it takes the item's events and wait places:
`ledger:memberOf` (the run), `ledger:onItem`, `ledger:joinedAt`, `ledger:joinedBy`, and on
leaving `ledger:leftAt` and `ledger:leftBy`. A leave **closes the interval and keeps the node**.
Membership history is a fact, and the score needs it. The join and the leave each also take the
item's next `ledger:itemRevision`, in the same update, as every record on an item does
(`ledger:joinedRevision`, `ledger:leftRevision`). **An event is inside an interval when its own
item revision lies between those two**, never when its date does. That is what "Ordering inside
an item uses `ledger:itemRevision`" below needs, and what the promise for an ended run rests on.
Ending a run allocates one revision on each member still open, in the end's own update.

Nothing else is stored. In particular, no score, no count, no total and no duration.

### Joining and leaving

- **Join**: `sink …:run:id:{id}:item item=12` (or `items=12,13,14`, one guarded update per
  item). It is refused with `Conflict` when the run is `draining` or `ended`, when the item is
  closed, and when the item is a current member of **another** run. The `Conflict` names that
  run and how to leave it. A second join to the same run writes nothing and answers `existing`,
  like a keyed append.
- **One current run per item, many over time.** An item may be in many runs, one after another:
  it leaves run A open (or A ends), then joins run B. It may not be in two runs at once.
  Otherwise an event inside both intervals would count in both scores, and whose `maxAgents`
  or drain applied to a claim would be ambiguous. The check is one clause in the join's
  guarded update, so two joins racing on one item leave exactly one membership (a test, like
  `close_race`).
- **Leave**: `delete …:run:id:{id}:item item=12`. It sets `leftAt` and leaves the claim, the
  state and the labels as they are. Ending a run leaves its open members open: every interval
  still open gets `leftAt` = the end, in the same update, so the items are free to join the
  next run.
- **Closing an item does not end its membership.** A closed member counts as done in its run.
  Reopening it puts it back among the open members.
- **Joining a closed item is refused**, so a run cannot score work done before it existed.
  Putting a run together after the fact (scoring last night's work) is an open question. See
  below.

### Draining, and the ledger halt

A run's state is **enforced only where it must be**: in the claim guard, and only for a
**first** claim. (Whether a past-dated import into an ended run's interval should be refused
too, which would be a second place, is left to the owner: see "Choices for the owner".)

- **`draining`** means finish what is in flight and start nothing new. A first claim of a
  current member is `Conflict`, naming the run and its state. Renewals, releases, hand-backs,
  closes and takeovers of an item already held still work, so in-flight work can finish and a
  lapsed one can be recovered. The dispatcher's override (`close:` or `write:`) may still claim,
  as it may pass a queue offer today, and the claim records that it did
  (`ledger:overrodeRun`). `next run={id}` offers nothing and gives `why: "run-draining"`. Joins
  are refused.
- **`ended`** is the same, plus every interval is closed, so former members are no longer
  members and the guard no longer applies to them.
- **`planned`**: members may join, and `next run=` offers nothing yet (`why: "run-planned"`).
  The guard does not refuse a claim of a planned member. Before a run starts, its members are
  ordinary items.
- **Order of a drain**: `state draining` → wait until `run:id:{id}` says `held: 0` → `state
  ended`. A move to `ended` while members are still held is a `Conflict` that names them, unless
  the move says `force=true` (dispatcher grant). Then held members leave the run still held, and
  the run's score shows them as left while held.
- **The ledger halt** (a separate item) is the ledger-wide stop. It is a ledger-level fact
  checked in the same claim guard. **A halt refuses everything that grants a new claim, and
  nothing else.** While a ledger is halted these are refused, each naming the halt: a first
  claim; a takeover (it grants a new epoch); a claim under the dispatcher's override; a join
  of an item's claim queue (`wait:item:{id}`) that would grant the claim at once. These still work: a renewal, a release, a hand-back, a fenced
  write, and a move of a run's state. So `ended` with `force=true` works under a halt, and the
  "stop at once" order below relies on that. A run's drain does **not** change: it still
  refuses first claims of its own members only. The two compose and do not depend on each
  other:
  - A halt does not change any run's stored state. `run:id:{id}` *composes* it: `running, but
    the ledger is halted since …`, and `next run=` gives the halt's reason first.
  - While the ledger is halted, a member of a draining run whose lease lapses cannot be taken
    over until the halt is cleared, and the dispatcher's override does not pass the halt
    either. The drain's own allowances (takeover of a held member, and the override recorded
    as `ledger:overrodeRun`) apply only when the ledger is not halted.
  - When both apply to one claim, the refusal given is the halt's, first, as `next run=`
    already gives the halt's reason first. After the halt is cleared, the drain's refusal (or
    its allowance) is what is left.
  - For a draining run with held members under a halt, `run:id:{id}` composes: `draining since
    …, and the ledger is halted since …: 3 held members cannot be taken over if their leases
    lapse until the halt is cleared`. It states the count and the remedy, never only a symbol.
  - Draining a run is the orderly stop of one run. A halt is the stop of everything, at once.
    To shut down in order: drain each run to `held: 0`, end it (so each score has its end), and
    then halt the ledger if nothing else may start. To stop at once: halt, then end each run with
    `force=true`.
  - Lifting a halt starts no run again, and ending a run lifts no halt.
  - If the halt is not built, a run's drain still works, because the guard clause is the run's
    own.

Cost: the claim guard gains one `FILTER NOT EXISTS` over the item's current membership and its
run's state. That is one triple pattern from the item, the size of the offer clause ledger #4455
added. It must be measured on `tests/claim_*` timings, as the offer clause was.

### Limits

| limit | stored as | the ledger | who enforces |
|---|---|---|---|
| how many agents | `ledger:maxAgents` | reports `agents: 4 of 3, over` on `run:id:{id}`, from the distinct holders of members held now | the dispatcher and the worker loops, which read it before taking a member. Enforcing it in the claim guard (a count over held members) is possible, and is left as a follow-up until a run goes over in practice |
| a stall timeout | `ledger:stallAfter` | composes `run:id:{id}:stalled`: members held longer than this with no hand-back, beside lapsed leases | the dispatcher, as with `lapse` today. No reaper |
| wall clock per item | `ledger:itemBudget` | reports members whose current claim has been held longer than this | the worker loop, which stops its agent (as `budget` does now) |
| a usage budget | `ledger:tokenBudget` | reports used against budget on `run:id:{id}:usage` | the worker loops. The ledger records tokens and never prices them |

The ledger enforces only the run's **state**. It enforces no limit. A limit depends on facts
the ledger learns late or never: usage comes from a session summary sent after the hand-back,
and a worker's plan limit is never sent at all. A ledger that refused on such facts would refuse
on stale data. This follows the ledger's existing rule: the doctor reports and does not repair,
and `next` offers and does not authorize.

## The score: a composition over history

`run:id:{id}:score` is stored SPARQL over the events already recorded, each restricted to the
membership interval it falls in. It is computed when read and cached like `counts`: the answer
declares the store's golden threads for the ledger's own graph (`graph_thread`) and for broad
updates and loads (`UPDATE_THREAD`, `LOAD_THREAD`), and the store cuts them by explicit request
when a write to that graph, an update or a load succeeds; beyond those, the kernel records only
the dependency on the score's own name.

**It reads no clock.** A duration is counted only for a span that has both ends. A span still
open is reported as `since <time>` and not as an age. So the answer changes only when a write
changes it, and a cached score is never stale, unlike `leverage` or the doctor's
`awaiting-age`. A reader that wants "waiting 3 h so far" subtracts it itself.

| figure | composed from |
|---|---|
| members, closed, open, held, awaiting the dispatcher | each member's state **as of the end of its interval** (the leave's revision; for an interval still open, the item's latest revision), derived only from recorded events up to that end and never from the item's current fields. See the table below |
| time to first claim: p50, p90, max | from `joinedAt` to the first `ClaimEvent` after it in the interval |
| time to claim again after a reject | from the rejecting comment's time to the next `ClaimEvent` |
| time to hand back: p50, p90, max | from a `ClaimEvent` to that holder's next hand-back on the item, as gonk's `median-claim-to-handback.rq` does |
| time to close: p50, p90, max | from `joinedAt` to the close `StatusEvent` |
| hand-backs, and rejected hand-backs | comments with `ledger:handBack`, and those named by a `ledger:rejects` |
| re-dispatches | `ClaimEvent`s on an item after a rejected hand-back on it, inside the interval |
| lapses, takeovers, releases without a hand-back | `LapseEvent`s, `ClaimEvent`s with `takeoverFrom`, and `ReleaseEvent`s with reason `released` and no hand-back since their claim |
| who worked it | the distinct `claimedBy` (holder) and `claimPrincipal` of the interval's `ClaimEvent`s, each with the count of items claimed and handed back |
| refusals | **not recorded.** The answer says `refusals: not in the ledger's history` and gives no number |

How each of the five counts is derived, for one membership interval that ends at revision `L`:

| count | as of `L` | the recorded events that give it |
|---|---|---|
| members | the item has a membership in the run | the membership records: `ledger:memberOf`, `joinedRevision`, `leftRevision` |
| closed | the item's latest status event at or before `L` is a close | `ledger:StatusEvent`s (close and reopen), by `ledger:itemRevision`, never one that carries `ledger:eventKey`. A member joins open (a closed item cannot join), so only status events inside the interval decide it. An imported close or reopen, sent through `…:{ledger}:history` at any time, is not one of them, so it cannot turn a member closed or open as of `L` |
| open | a member that is not closed | the same status events |
| held | the item's latest `ledger:ClaimEvent` at or before `L` has no `ledger:ReleaseEvent` for it after it and at or before `L` (reason `released`, `closed` or `takeover`; a takeover's own `ClaimEvent` is the later claim) | `ClaimEvent`s and `ReleaseEvent`s, never one that carries `ledger:eventKey`. The claim may come from before the join, since an item may join held, and that is exactly where a history-only import would otherwise land: an imported `ClaimEvent` has no revision, sorts before every record that has one, and so would be "the latest claim at or before `L`" for a member never claimed in this ledger, even when an importer sends it after the run ended. The filter keeps it out, so `held` follows only the claims and releases this ledger granted. A lease that ran out does not free an item (README, `ledger:leaseExpires`), so neither a lapse nor a lease's expiry changes it, and renewals, which write no event, do not need to |
| awaiting the dispatcher | a hand-back comment at or before `L` that no `ledger:rejects` at or before `L` names, with no close or reopen status event after it and at or before `L` | hand-back comments (`ledger:handBack`, or `ledger:handedBackBy`), the comments that carry `ledger:rejects` (every clearing comment writes one, a dispatcher's comment included), and `StatusEvent`s. The hand-back may come from before the join |

Every one of these reads two kinds of record, and no others: records that carry an item
revision at or before `L`, and the records with no revision that **the ledger itself wrote**
before revisions existed (before ledger #4199). It never reads a history-only record that an
import principal sent through `…:{ledger}:history`. Such a record also carries no revision, and
`ledger:itemRevision` in `src/vocabulary.ttl` lists it before every record that has one, the way
it lists the ledger's own old records. What tells the two apart is `ledger:eventKey`, which only
a history batch writes and which touches nothing on the item. So every count, `held` and
`closed` included, filters out any record that carries `ledger:eventKey`.

The ledger already tells them apart in some queries, but not in the one that orders history.
The history face (`src/endpoints/history.rs`) marks an event `imported` by `ledger:eventKey`.
But it orders both kinds together, before every revisioned event, so "at or before `L`" in
history order would admit an import. The write paths' counts already leave imports out with
`not_imported` (`src/endpoints.rs`, used by `src/endpoints/counts.rs` and
`src/endpoints/across.rs`): `FILTER NOT EXISTS { ?event ledger:eventKey ?imported }`. No score
question exists yet, so **the build must add the same filter to every score question** in
`src/run/*.rq`, not only to the five counts.

None of them reads `ledger:awaiting`, `ledger:claimedBy` or `ledger:status` on the item. A
hand-back or a clearing written before those terms were typed (before ledger #3071), or a
record the ledger wrote before revisions, is counted the way history orders it and marked
approximate, as below. Those records cannot change later either. Every write the ledger's
resources make now takes a revision, and the only revision-less records they can still add are
history-only imports, which the filter leaves out.

Every figure's JSON carries `question`, the IRI of its `urn:iki:ledger:run:question:name:{name}`, so
a reader can run the query that counted it.

**Ordering inside an item uses `ledger:itemRevision`, never the clock.** "The first claim after
the join" and "the claim after the reject" are within one item, which is exactly what revisions
order (README, "Commit order"). Durations still use wall time (`dcterms:created`), as gonk's
median does. Records from before revisions existed sort as the README describes, and are marked
approximate in the score as they are in history.

**Usage is its own resource, `run:id:{id}:usage`**, because it reads another graph. It sums the
session summaries of members (`ledger:sessionItem`) whose hand-back (`ledger:handBackEvent`) is
inside an interval, whenever the summary itself was recorded: sessions,
`wallClockMs`, and each token category, overall and per model. It is readable under
`summaries:{ledger}` (with the session graph's store read grant) as well as `read:{ledger}`. It
names items by number only, never by title, as `sessions` does. It has no cost field. The ledger
does not price tokens, and pricing stays with gonk, which knows the plan.

### Once a run has ended, its score does not change

**Promise: once a run is `ended`, its score never changes, and nothing is stored to make that
true.** At `ended` every interval is closed (see "Joining and leaving"). Every figure, the five
counts above included, reads only records whose item revision is at or before the end of an
interval, plus the revision-less records the ledger itself wrote before ledger #4199, and never
a history-only record an import principal sent (one carrying `ledger:eventKey`). Any later write takes a higher revision on its item, so it has nowhere to land. Each
kind of write that can still happen against a former member:

| write after `ended` | why it cannot move the score |
|---|---|
| a comment, a label | its revision is after `leftRevision`; no figure reads a comment or a label edit outside an interval |
| a claim, a re-dispatch | the `ClaimEvent` is after `leftRevision`, so it is not a first claim, not a re-dispatch and not "who worked it", and `held` reads no claim after `L` |
| a hand-back, a reject | the hand-back comment or the comment carrying `ledger:rejects` is after `leftRevision`, so no count, no duration and no `awaiting the dispatcher` reads it |
| a close, a reopen | the `StatusEvent` is after `leftRevision`, so `closed` and `open` keep the value they had at `L`, and no time to close reads it |
| a release | the `ReleaseEvent` is after `leftRevision`, so `held` keeps the value it had at `L` |
| a lapse of a former member | the dispatcher's sweep writes the `LapseEvent` with its own revision, after `leftRevision`, even when its `ledger:lapsedAt` is earlier. It is outside the interval, and `held` never reads a lapse |
| a takeover of a former member | its `ClaimEvent` and its `ReleaseEvent` (reason `takeover`) are both after `leftRevision` |
| a member held when the run was ended with `force=true`, handed back later | it counts as `held` at `L` and is shown as left while held. The later hand-back and release are after `leftRevision` and change nothing |
| an import dated inside a closed interval | **open**: see "Choices for the owner". Until the owner chooses, the promise does not cover it |

Four writes are **exceptions**, and each is named, not hidden. A delete and a purge are the
only two that an ordinary caller can make through the ledger's resources. A load and a raw
update are made at the store.

- **A former member deleted (recoverably).** A delete moves the item's quads, memberships,
  events and comments to the ledger's `…:deleted` graph, and the score reads only the ledger's
  own graph. So **every figure that counted the item stops counting it**: `members` drops by
  one; `closed`, `open`, `held` or `awaiting the dispatcher`, whichever counted it, drops by
  one; its samples leave every duration (so a p50, p90 or max can move); its hand-backs,
  rejects, re-dispatches, lapses, takeovers and releases leave their counts; and its claims
  leave "who worked it". The score is then what it would be had the item never joined. The
  ledger has no undelete resource, so bringing the item back is a store-level act, the load or
  update below.
- **A former member purged.** On the score, it does the same as a delete, figure for figure.
  The difference is only that the content is destroyed and cannot be brought back. A purge of
  an item that was already deleted changes nothing more, because the delete already took it
  out of the score. The membership record is not kept: keeping a node under a purged item
  would keep the purged item's history, and a purge exists to remove it. The tombstone is the
  record of the purge, as it is today. The score does not say why its figures moved.
- **A store-level load or restore.** It replaces or adds history without going through the
  guards, so it can change any score, ended or not.
- **A raw SPARQL update at the store.** It bypasses the ledger's guards in the same way, and
  is an exception for the same reason.

**Usage is not covered by the promise.** `run:id:{id}:usage` counts a summary by its hand-back
(see above). A summary is sent after its hand-back, so it can be recorded after the run has
ended, and then it counts. The promise would hold for usage only if usage were stored at
`ended`, and it is not stored. Usage's answer says `as of` its newest summary and never says it
is final.

**What a reader gets for caching.** An ended run's score may be served with a validator that
never changes, because the validator is taken from the answer's bytes and the bytes do not
change. The score's cache entry is still cut as above, by every write to the ledger's graph, so
it is computed again. What it computes is the same bytes, with the same validator, so a
dashboard's `If-None-Match` poll for an ended run gets `304`. A delete or a purge of a former
member is an ordinary write to the ledger's graph. It cuts the same thread, the score computes
to new bytes, and the validator changes once. A load or an update cuts `LOAD_THREAD` or
`UPDATE_THREAD`, and the validator changes if, and only if, the bytes do.

## Capabilities

| action | grant |
|---|---|
| create a run, move its state, join and leave members, set limits and lanes | `close:{ledger}` or `write:{ledger}`, the dispatcher's grants, with a principal (as `note` requires). No grant of its own |
| read a run, its members, waiting, stalled and score | `read:{ledger}` |
| read a run's usage | `summaries:{ledger}` or `read:{ledger}`, plus the session graph's store read grant |
| claim a member | unchanged, `claim:{ledger}`. The guard adds the run-state clause |

A worker cannot join, leave or drain. Those change what other workers may take, so they belong
to the dispatcher, as labels and notes do now.

## Faces

Plain text first, following [ACCESSIBILITY.md](../../ACCESSIBILITY.md): a sentence a person can
act on, a state in words and never only in a symbol, and a remedy with every refusal.

```text
$ source urn:iki:ledger:acme:run:id:01m9…
run 01m9… "Night run, 2026-12-06": running since 2026-12-06T22:00:00.000Z, started by urn:iki:gonk:passkey:…
members: 40 (12 closed, 21 open, 5 held, 2 awaiting the dispatcher)
agents: 5 holding now, limit 6
lanes: worker:pool agent:claude; worker:pool agent:codex
$ sink urn:iki:ledger:acme:run:id:01m9…:item item=12
Conflict: acme#12 is already in run 01m7… "Day run" (since 2026-12-06T09:00:00.000Z); leave it first with `delete urn:iki:ledger:acme:run:id:01m7…:item item=12`
$ sink urn:iki:ledger:acme:claim item=30 content=lane-a
Conflict: acme#30 is in run 01m9…, which is draining since 2026-12-07T06:00:00.000Z, so no new claim starts; the run's held items may finish
```

JSON and Turtle follow the existing faces (`schema: 1`, additive). `run` and `item` in an
answer are `{number, display, iri}`.

## gonk's Dashboard

A **Runs** tab, beside Ledgers and Agents. It follows the rules those tabs follow: its own URL,
it costs nothing until it is shown, it polls every 30 s with `If-None-Match`, and it is read
under the viewer's capability, so a ledger the viewer may not read is absent.

- `/dashboard/run`, `urn:iki:gonk:page:dashboard:run`: one table per ledger with a row per
  run that is not ended, plus the last five ended. The columns: name, state in words (with the
  halt, if any, and for a draining run under a halt, that its held members cannot be taken over
  until the halt is cleared), started by and when, members (closed of total), held now against `maxAgents`,
  stalled, awaiting the dispatcher, and the p50 time to first claim and to close.
- `/dashboard/run/ledger/{ledger}/id/{id}`,
  `urn:iki:gonk:page:dashboard:run:ledger:{ledger}:id:{id}`: one run.
  The score table, with each number a link to `/sparql` running its `question` (as the Agents
  tab links now). Who worked it, per holder after `gonk.holder.alias`. Waiting and stalled
  members, each a link to its item. Usage against `tokenBudget`, and a cost only if gonk's
  configuration prices the model. "Refusals: not recorded" shown as text, never as a zero.
- These two pages are singular, type first, and partitioned by named keys, in the path and in
  the page's name alike. The Ledgers and Agents tabs' older names do not follow that rule, and
  they are not renamed here. The tab's visible label stays "Runs", because it is text a person
  reads and not a name.
- The forms already go through `/act`, which builds targets from the ledger's naming: drain,
  end (with `force`), join and leave are ordinary Sinks on the ledger's resources, and the
  ledger's checks decide.
- The charts are tables first. Any chart of time to claim follows the starter's
  `docs/ui-conventions.md` and has the table beside it, because the numbers are the content.

Cost: with `R` runs shown, one load asks `R` run reads and `R` scores after a write to the
ledger, and nothing between writes, because the score reads no clock.

## Tests for the build

Each test is named for what it shows, as the existing suite is.

- `run_lifecycle.rs`: create (keyed once), `planned → running → draining → ended`, a refused
  move is a `Conflict` that names the current state, `ended` while held is refused without
  `force`, and every move records who and when.
- `run_membership.rs`: join and leave keep the interval; a second current run is refused and
  named; joining run B after leaving A works; joining a closed item or a draining run is
  refused; two joins racing on one item into two runs leave exactly one (the `close_race`
  pattern); deleting and purging the item removes its memberships; `run:item:{n}` lists them
  all.
- `run_drain_guard.rs`: a first claim of a member of a draining run is refused and writes
  nothing; renewal, release, hand-back, close and takeover still work; the dispatcher's
  override claims and records `overrodeRun`; non-members are not affected; `next run=` excludes
  with `run-draining`; the queue's offer and the drain compose (an offer to a member of a
  draining run is not made). Under a halt, a takeover of a draining run's lapsed member is
  refused naming the halt, and so is the dispatcher's override; after the halt is cleared both
  work as the drain allows; a state move to `ended` with `force=true` works while halted.
- `run_score.rs`: a scripted run on a hand-moved clock, whose every figure equals the one
  computed by hand in the test; events before a join and after a leave are not counted; an item
  in two runs one after another splits its events between them; re-dispatch counts a claim
  after a reject and nothing else; the answer is the same at two clock readings with no write
  between them, and changes after one; refusals are reported as not recorded. Each of the five
  counts is checked as of `L` against the item's current fields made to disagree with it (a
  member closed, reopened and claimed after the end). After `ended`, each write in the promise's
  table is made against a former member: a comment, a label, a claim, a re-dispatch, a
  hand-back, a reject, a close, a reopen, a release, a lapse recorded by the sweep with a
  `lapsedAt` before the end, a takeover, and the hand-back of a member held at a forced end.
  The score's bytes are identical before and after each one, and so is its validator. Each
  exception has its own test that shows exactly what changes:
  - a recoverable delete of a former member: every figure that counted it stops counting it,
    so the score's bytes equal those of the same scripted run with that item never joined, and
    the validator changes once;
  - a purge of a live former member: the same bytes as after a delete, the same comparison;
  - a purge of a former member already deleted: the bytes and the validator do not change
    again;
  - a load that adds an event inside an interval: the score changes by that event, and the
    validator changes;
  - a raw SPARQL update that removes a former member's close `StatusEvent`: `closed` drops by
    one, `open` rises by one, that item's time to close leaves the durations, and the
    validator changes.
  After `ended`, a history-only `ClaimEvent` imported through `…:{ledger}:history` for a
  former member that was never claimed leaves `held` and the score's bytes unchanged; so does
  an imported close `StatusEvent` for a former member that ended open, which leaves `closed`
  unchanged. The past-dated import gets the test of the option the owner chooses (see "Choices for the
  owner"). Usage after a late summary changes, and says `as of`.
- `run_usage.rs`: under exactly `summaries:{ledger}` and the session graph's read grant, usage
  reads and has no titles, and the run, its members and its score are each `Denied`.
- `run_at_scale.rs`: a run with 1,000 members and 20,000 events, with the score's cold read
  measured, as `counts_at_scale.rs` does, and the claim guard's added clause measured against
  `main`.
- `faces.rs` and `conformance.rs`: every plain line above, and every refusal's sentence and
  remedy; `run` is refused as a ledger name.

## Recommendation

1. **Build the run as its own resource, `ledger:Run`, not as an item level.** Store the run's
   definition, its state and its membership intervals. Compose everything else.
2. **One current run per item, with join and leave kept as intervals**, so scores add up and
   no event counts twice.
3. **Enforce the run's state, only on first claims, and only that.** Report the limits and
   leave their enforcement to the dispatcher and the worker loops. Revisit `maxAgents` in the
   guard if runs go over it in practice.
4. **Make the score a clock-free composition over the history already recorded**, with each
   figure linked to its question. Say plainly that refusals are not in the history, rather than
   recording them.
5. **Build it in this order**: membership and state (with the guard) → `run=` filters and the
   aliases → score → usage → gonk's Runs tab. Each step is useful on its own, and the guard's
   cost is measured before the rest is built on it.
6. **Before reserving `run`**, check `urn:iki:ledger:ledgers` on the live hosts for a ledger
   already called `run`. A reserved word would make it unreachable through the short form.

## Open questions

- **Runs after the fact.** Should a dispatcher be able to group work already done ("score last
  night"), with dated joins checked against history, as an import principal dates events now?
  This design refuses it, so a score never covers work done before its run existed.
- **Runs over several ledgers.** One run per ledger, grouped by a shared `key=`, or a parent
  run? Nothing here prevents either one later.
- **`maxAgents` in the guard.** Worth one counted clause on every first claim of a member? Only
  if runs actually go over the limit.
- **A typed dispatch.** The `Dispatch:` comment is text. A typed dispatch (as decisions and
  notes became typed comments) would let a score time from dispatch rather than from join.
  That is a separate item, and this design does not depend on it.

## Choices for the owner

These are open until the owner decides. The promise for an ended run lists the import as open
until then.

### An import dated inside an ended run's interval

An import principal (`ledger:Importer`) can write a record whose date lies inside a membership
interval of a run that has already ended. In the README, every write path that can carry a
past date on an existing item is:

1. the history Sink, `…:{ledger}:history` (claim, release, edit and status events, history
   only, with `ledger:eventKey` and **no** item revision);
2. a comment's `created=`;
3. a close's `closed-at=`;
4. `created=` on the link Sink and its Delete, within a ledger and across ledgers;
5. `created=` on the state Sink;
6. `created=` on the label and unlabel, defer and resume, about and unabout, item edit and
   reopen Sinks and the Deletes beside them.

Filing with `created`/`modified` makes a new item, which was never a member, so it is not on
the list. Paths 2 to 6 change the item and take a revision after `leftRevision`. Path 1 takes
none, and that alone would not keep it out: a record with no revision sorts before every record
that has one, so it would land "at or before `L`" in every interval. Path 1 stays out of the
score because every score question filters out records that carry `ledger:eventKey`, which
every history-only import carries (see "How each of the five counts is derived"). So by the
interval rule in "What is stored" and that filter, none of the six lands inside an ended
interval today. The choice is whether that is the right answer.

- **(a) Refuse it.** Every one of the six paths gains a check: does the date fall inside a
  closed interval of a former member of an ended run? That is a second place where a run's
  state is enforced, beside the claim guard, on six write paths and not on one, and each is
  tested. Recommendation 3 would then need rewording. The refusal:

  ```text
  Conflict: acme#12 was in run 01m9… "Night run", which ended at 2026-12-07T08:00:00.000Z, and created=2026-12-07T03:00:00Z falls inside its membership (2026-12-06T22:00:00.000Z to 2026-12-07T08:00:00.000Z), so the ended run's score would change; send the event with a date outside that membership, or leave it in the source's history
  ```

  The cost is one guarded clause per path, over the item's memberships, and an importer's
  faithful replay of a source can now be refused for a reason the source never had.
- **(b) Accept it, and name it as an exception that changes the score, as a load is.** The
  score would place records by date as well as by revision, and would drop the
  `ledger:eventKey` filter: a history-only event (path 1) by its `dcterms:created`, which needs a second placement rule in every score question, since
  such an event has no revision. Any enrolled importer could then change an ended run's score,
  so the promise has a fifth exception, made through an ordinary resource. The validator
  changes on such an import.
- **(c) Exclude it from the score.** The score counts what happened in this ledger during the
  run, in commit order. That is what the interval rule already gives, so nothing is built. It
  is the README's own rule for "only what happened in this ledger" (filter on
  `ledger:eventKey`). The disagreement it brings: an item's history can show an event dated
  inside the run's dates that the score does not count. The score's answer says so in a fixed
  sentence ("counts what was recorded during the run; events an importer recorded later with
  an earlier date are not counted"), so the sentence does not change either.

**Recommended: (c).** It keeps the claim guard as the one place where a run's state is
enforced, which is what approved recommendation 3 says. It costs nothing to build, and it keeps
the promise with four exceptions, none of them an import. The test, if the owner chooses (c):
each of the six paths writes an event dated inside a closed interval of a former member, and
the score's bytes and validator are identical before and after. For (a): each path is refused
with the sentence above and writes nothing. For (b): each path changes exactly the figures its
event falls in, and the validator changes.

### The score's counts: nothing has to be snapshotted

All five counts in the score's first row (members, closed, open, held, awaiting the
dispatcher) can be derived from recorded events as of the end of an interval. The table under
"The score: a composition over history" names the events for each count, so no count needs a
stored snapshot. The derivation rests on one stored fact, which this note now states in "What
is stored": a membership records the item revision of its join and its leave. With dates only
(`joinedAt`, `leftAt`), a later write whose clock or claimed date fell inside the interval
would be counted, and the promise would not hold. If the owner would rather not have the two
revision terms, the promise has to come out of the note.

