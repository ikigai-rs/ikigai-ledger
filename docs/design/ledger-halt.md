# Design: a ledger-level halt that `next` and `claim` honor

Status: **proposed**. This is the spike for ledger #4753 and is not built. Nothing in it is
implemented, and nothing is built until the maintainer approves the recommendation at the end.

## Decisions for the owner

The recommendation is decision 1. Decisions 2 to 27 record choices for the build, including
those already settled by the run note or the close-condition release.

1. **Build the whole-ledger halt as described, with no scoped halt.** Recommended. See
   "Recommendation". The alternative builds it with a halt scoped to a label as well; it costs
   a guard clause with a `UNION` per scope and frozen labels on matching items, as
   "Narrower halts" sets out.
2. **A halt needs a principal.** Recommended: the Sink and the Delete are refused
   (`Denied`, naming the missing principal) when the capability carries none. Root and a host
   with no principals carry none, and then nobody is recorded ([`src/attribution.rs:120-123`][attribution-l120-l123]).
   Of the two sibling notes, ikigai-ledger PR 171 requires a principal for a run's writes, and
   ikigai-ledger PR 172 requires one only for an acknowledgment. The alternative records
   `nobody recorded` and lets root halt.
3. **History lives on new `HaltEvent` nodes read at `halt:history`.** The item asked for "the
   item history the ledger already keeps". A halt is not an item, and an item's history is
   read at `item:{id}:history`. Recommended: new nodes, written with the same attribution
   machinery, so the wording matches. The alternative keeps the halt on an ordinary item
   under a reserved key and reuses `item:{id}:history`; it costs the guard a lookup by key,
   and it puts the halt where anyone with `write:` can edit, close or relabel it, which is the
   convention this item set out to replace.
4. **A halt refuses first claims, takeovers, the dispatcher's override, and a join that would
   claim.** Settled in [the run note](run.md).
   A run's drain allows takeovers and the override only while the ledger is not halted.
5. **Clearing is under the same grant as setting.** Recommended: one `halt:{ledger}`. The
   alternative is a second grant for clearing, so that, say, an on-call person may halt but
   only a lead may clear; it costs a second `Need`, a second family and a second row on
   every grant list, and an operator who halts at night may then be unable to undo a mistake.
6. **A halt never expires.** Recommended: no timer. The doctor shows its age as a fact
   (open question 3). The alternative is an optional `until=` after which the halt clears
   itself; it costs a clock in the guard (the clause compares with the kernel's time) and a
   clear that nobody wrote, which the history must then record as made by the timer.
7. **The reason is required to set and optional to clear, and is bounded.** Recommended: the
   reason is trimmed of leading and trailing white space first, and then must be one line of
   1 to 200 characters. On a set, an empty or blank reason is `InvalidArgument`, as is a
   newline or a longer text, because the reason is spliced into one-line faces. On a clear,
   the same trim applies; an empty or blank reason after the trim means "no reason given"
   (the engine sends an empty `content` on every delete with no body, see "Delete: clear the
   halt"), and a non-empty one is held to the same bound. The alternative is no bound, with
   the faces truncating.
8. **The halted `next` shape.** Recommended: every ready item moves to `excluded`, as in
   "`next`", with its cost stated there. The alternative is a count for `halted` plus only the
   items excluded for their own reasons. Choose before building.
9. **A second halt writes nothing and loses its reason.** Recommended. A Sink learns which
   happened from the answer's `outcome` (`halted` or `already-halted`) in JSON and from its
   first words in plain (see "Arguments and answers"). The alternative refuses a second halt
   as `Conflict`; it costs a script that halts "to be sure" a failure it must handle, and it
   still records only one reason.
10. **A clear without `halt=` clears whatever stands.** Recommended; `halt=` is optional.
    The alternative makes `halt=` required, as a fenced write's `epoch=` is; it costs one read
    before every clear, and a person typing a clear in a hurry must first look up the number.
11. **The reason and the principal are shown to every reader of the ledger and in every
    refusal.** Recommended. `urn:iki:ledger:ledgers` lists only the ledgers the caller may
    read ([`README.md:313`][README-l313], and its JSON row "filtered by the same read grants" at
    [`README.md:955`][README-l955]), so its `halted` flag shows a halt only to a reader of that ledger. The
    alternative shows only "halted" and keeps the reason and principal to the `halt` source.
12. **What in gonk carries `halt:`.** gonk's ledger authority (ikigai-gonk `src/grants.rs`
    at `387eab7`) is a chain, read, worker, write, delete, purge, with audit beside it. Not
    every rung is "the one below, plus": `Worker` is "`Read` (not `Audit`), plus" (`:49-50`),
    and `Delete` does not hold `Audit`, which only `Purge` holds (`:38-39`). But `Write`,
    `Delete` and `Purge` each hold the rung below them ("…plus", `:54`, `:57`, `:60`). A rung
    placed above `write` and below `delete` would therefore also be held by every `delete`
    and `purge` holder. Recommended: not
    a rung. A separate flag beside the ladder, `--ledger L=halt`, combinable with any rung as
    `L=audit` already combines with `L=delete`, so that neither `write`, `delete` nor `purge`
    carries a halt. The alternative is the rung above `write`, and then `delete` and `purge`
    holders halt too.
13. **Per ledger only.** Recommended: no "halt them all". An operator halts each ledger.
    The alternative is a host-wide halt (a resource outside any ledger, under a grant over
    every ledger); it costs a grant that covers ledgers the caller may not otherwise read, and
    a guard clause that reads a second graph on every claim.
14. **Offers are withdrawn, not frozen.** Recommended (see "The claim queue"). The
    alternative freezes each offer's clock for the halt and resumes it after the clear; it
    costs an offer field for the paused time, and every reader of `ledger:offerExpires` (the
    sweep, `Queue::effective`, `next`) must then subtract it.
15. **The names.** Recommended: `…:halt`, `…:halt:history`, `urn:cap:ledger:halt:{ledger}`,
    and the nine terms (`ledger:HaltEvent`, `ledger:onHalt`, `ledger:haltSeq`,
    `ledger:haltEventSeq`, `ledger:haltedSince`, `ledger:haltReason`, `ledger:haltPrincipal`,
    `ledger:haltAction`, and `ledger:haltedBy` on `next`'s selection). The alternative is
    `pause` for `halt`, rejected here because a pause reads as something that resumes by
    itself, and decision 6 says a halt never does.
16. **Waking a sleeping lane after a clear.** Recommended: cap an idle lane's sleep at `poll`
    while its last answer was halted. The alternative, parking on the transition feed, needs a
    feed entry that names no item (open question 2).
17. **What a peer over a mount or a layer sees.** One process owns a store, and a second
    reaches it "over the wire (IPC, QUIC, mount-over-wire)" ([`README.md:220-223`][README-l220-l223]). That a
    mount forwards each request to the owning host, which then enforces the halt, is
    **unverified**: no test in this crate pins it, and no test here opens a mount
    (`grep -rn mount tests/` finds none). Recommended: the test that claims through a mount on
    a halted ledger and expects the halt refusal (test 36) is written first, and fails until
    the halt exists; the guard's build item is not done until it passes. If this crate cannot
    open a mount in a test, test 36 lives with the mount's own tests in the repository that
    provides mount-over-wire, which this note did not read, and the guard's build item names
    it there. The alternative, if a mount does not forward, is to treat a
    mount as path 1 treats the layer mirror (the mounting host reads the halt itself). A layer
    mirror does not read `next`: see path 1 and decision 23. A peer on an older host sees
    `NotFound` for `halt`.
18. **The version.** Recommended: a **patch**, starting with 0.27.7, the next patch after
    0.27.6. The halt is additive apart from reserving its name. Decision 24 records the
    precedent for reserving a ledger name in a patch.
19. **One spelling for "proceed anyway, recorded".** ikigai-ledger PR 171 uses `force=true`
    and ikigai-ledger PR 172's family uses `override=<reason>`. Recommended: this note has no
    bypass, and the three notes agree on one spelling, `override=<reason>`, for the cases that
    have one. A halt does not honor it. The alternative keeps each note's own spelling.
20. **A state move into work while halted** (path 7). Recommended: allowed, and the note
    says so. The alternative refuses a move into a state that starts work.
21. **Checks before building.** Recommended: check `urn:iki:ledger:ledgers` on the live hosts
    for a ledger named `halt` before reserving the name (ikigai-ledger PR 171 asks the same of
    `run`), and measure the new guard clause on the `tests/claim_*` timings before merging
    (ikigai-ledger PR 171 asks the same of its clause). The alternative is to build first
    and measure in the pull request.
22. **A person's deliberate hold.** A claim can be of kind `person`, "a person deliberately
    holding an item" (`ClaimKind::Person`, [`src/claim.rs:50-51`][claim-l50-l51]). Recommended: a new person
    hold is refused during a halt like any new claim, and one already held runs on like any
    held claim. A halt is a stop of everything new, and an operator who needs to hold an item
    clears the halt or works without a claim (see "Open questions"). The alternative lets a
    `person` claim through, which makes the claim kind, which a host stamps, a bypass.
23. **An offer already pending in a layer when the halt lands (the mirror gap).** gonk's layer
    mirror may have offered an item to a peer before the halt, and the peer may take it
    after. The ledger refuses the mirror's claim, but the mirror "never reverses a take"
    (ikigai-gonk `src/mirror.rs` header at `387eab7`), so the peer works an item the ledger
    did not claim for it. Recommended: gonk's build item makes the mirror, on reading a halt,
    withdraw its standing offers the way the ledger withdraws its own, and makes a take that
    the ledger refuses as halted show on the Dashboard as an unclaimed take, by name
    (tests 39 and 40). The
    alternative accepts the gap and states it in gonk's upgrade notes.
24. **Patch or minor.** Settled by ledger #4825: 0.27.6 reserved `acknowledgment` in a
    patch. The halt follows that precedent (decision 18).
25. **A host whose store holds a ledger named `halt`.** Add `halt` to the crate's reserved
    names beside `acknowledgment`, and to the names that [`condition::preflight`][preflight]
    refuses. The hosts' build items call preflight at boot, before serving. A refusal names
    the ledger and the remedy instead of silently leaving the ledger unreachable.
26. **Moving a ledger named `halt` out of the way.** Use the shipped
    [`ikigai_ledger::condition::RENAME_LEDGER_UPDATE`][rename] before upgrading, as the
    [0.27.6 release notes][release-notes] describe. Run it through `urn:iki:store:update`
    under root on the old release, against a backup. It rewrites the ledger's name-bearing
    IRIs across graphs and moves the ledger graph, graveyard and session graph. Literals
    such as stored display strings are not rewritten. No new rename tool is needed.
27. **The bypass.** Recommended: no bypass (see "Open questions"). The alternative is
    `override=<reason>` (decision 19), recorded on the claim event, under both `halt:` and
    `claim:`.

## The claim, checked

Operators who run several unattended agents against one ledger need to stop them all at once.
Today each lane has to follow a convention, and the ledger itself enforces no halt. The
premise still holds at [0.27.6][release]. Historical ledger citations are pinned to 0.27.4 (`fc3daa4`)
unless a newer release is named.

- **The ledger has no halt.** `src/` has no halt, pause or freeze state. The guarded update that
  takes a claim (`claim_update` in [`src/endpoints.rs`][released-endpoints]) checks four things: the item is open, the
  epoch fence, the holder, and the claim queue's offer clause (`wait::claim_clause`). It never
  checks the ledger. `next` ([`src/select.rs`][released-select]) leaves an item out only for reasons the item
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

The plain face is one or two sentences, in words:

```text
acme is halted (halt 3) since 2026-12-06T17:45:05.000Z, by urn:iki:principal:ops (verified): rotating the deploy key
acme is not halted. Halt 3 was cleared at 2026-12-06T18:02:11.000Z by urn:iki:principal:ops (verified): key rotated
acme has never been halted
```

The JSON face is `{schema, ledger, halted, halt, since, by, author, reason, cleared}`.
`halted` is a boolean. `halt` is the halt's number. `cleared` is present only when the
ledger is not halted, and describes the last clear. Turtle is the node itself.

### Sink: halt the ledger

`sink urn:iki:ledger:acme:halt` takes the reason as content. The reason is held to decision
7: trimmed, then one line of 1 to 200 characters. An empty or blank reason, a newline or a
longer text is refused as `InvalidArgument` and nothing is written, because the reason is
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
  the claim's Delete does for a release note. The engine puts a delete's trailing value into
  `content` on every delete, declared or not, and attaches an **empty** `content` to every
  delete typed with no body; only reading a batch's stdin depends on the declaration
  (ikigai-engine `crates/ikigai-engine/src/engine.rs:2158` and `:2176-2182` at `a875d45`).
  So the Delete always receives a `content`, and:
  - an empty or blank `content`, after decision 7's trim, is no reason;
  - when `reason=` and a non-blank `content` both arrive, `reason=` wins, and the `content` is
    ignored, as the inline argument is the one the caller typed on purpose;
  - a non-blank reason from either is held to decision 7's bound (one line, 1 to 200
    characters after the trim), and a longer one is `InvalidArgument` with nothing cleared.
- **Who is recorded on a clear depends on the capability.** `Attribution::committer` records
  the committer only when the capability carries a principal, and nobody when it does not
  ([`src/attribution.rs:120-123`][attribution-l120-l123]). Root, and any host that mints no principals, carries none.
  Then the event has no committer and no author, and its plain line says `by nobody recorded`
  rather than naming someone. A halt with no record of who set it is the failure the item set
  out to fix, so **decision 2** puts "a halt needs a principal" to the owner. Of the sibling
  notes, ikigai-ledger PR 171 requires one for a run's writes and ikigai-ledger PR 172 only
  for an acknowledgment.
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
`ledger:haltEventSeq` (the event's number `n`, which JSON's `events[].n` reads),
`ledger:onHalt` pointing at the halt node, `ledger:haltSeq` (the halt's number, shared by a
halt and its clear), `ledger:haltAction` (`halted` or
`cleared`), `ledger:haltReason` when one was given, `dcterms:created` from the kernel clock,
and the committer and author terms that `Attribution::committer` writes on an item's events.
Who and why are recorded with the same machinery and the same verified, claimed-by-a-delegate
or claimed wording as an item's history, and only when the capability carries a principal (see
"Delete: clear the halt" and decision 2). The events are not on an item, because a halt is not
an item. That is the point of the design: the convention item failed precisely because
anything with `write:` could edit it, close it, or simply not read it.

### History

`…:halt:history` needs `read:{ledger}` and lists the events in event order
(`ledger:haltEventSeq`); a halt and its clear share one `haltSeq`, so that number does not
order them. Its plain face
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
  ([`src/endpoints.rs:208-215`][endpoints-l208-l215]). `halt:` declares its own floor, `urn:cap:ledger:halt:*`, so
  it is never covered by that one.
- gonk has no "operator grant" for a ledger. Its ledger authority runs from read through
  worker, write, delete and purge, with audit beside that ladder. Worker includes Read,
  not Audit, and Delete does not include Audit either (ikigai-gonk [`src/grants.rs:27-62`][grants-l27-l62]
  at `387eab7`). What carries `halt:{ledger}` is **decision 12**. The published worker
  grant must not carry it.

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
| A claim under `close:` or `write:` (the dispatcher's override of an offer) | `Conflict`, names the halt. A halt honors no override (decisions 19 and 27). |
| `sink …:wait:item:{id}` on a free item nobody is offered (claims at once) | `Conflict`, names the halt; the place is **not** taken either, so the lane retries the whole join after the clear |
| `sink …:wait:item:{id}` on a held item (join or renew a place) | Allowed. A place grants no authority. |
| `sink …:claim renew=true` | Allowed, including an expired lease that is still held |
| `delete …:claim`, hand-back comment, fenced writes with `epoch=` | Allowed |
| `append`, `comment`, `acknowledgment`, `close`, `reopen`, `label`, `link`, `defer`, edits | Allowed. A halt stops taking work, not writing to the ledger. The acknowledgment Sink (0.27.6) writes a comment of its own kind. |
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
   ([`src/endpoints.rs:6458`][endpoints-l6458], [`src/endpoints.rs:6465`][endpoints-l6465], [`src/endpoints.rs:6881`][endpoints-l6881]), so the clause is **not** unconditional. It
   follows the guard:
   - `Guard::ExpiredFrom` (a takeover, a new epoch): the clause applies.
   - `Guard::FreeOrMine` (a plain claim): the clause applies only when the item has no
     holder. A holder's plain re-claim, which renews today ([`README.md:1659`][README-l1659]), carries the
     clause as `FILTER(NOT EXISTS { halt } || EXISTS { <item> ledger:claimedBy <holder> })`
     and is allowed. Path 2 in "Paths a halt does not cover by itself" says so.
   - `Guard::Mine` (`renew=true`): no clause. It cannot take a free item.

   A halt that lands between the read and the write empties the update. The post-write check
   that already exists ("`after.claimed_by` is not this holder") then reads the halt and
   returns the halt refusal, not a misleading "was claimed by someone who has since released
   it".

The guard is on the claim update, so every path that writes `ledger:claimedBy` goes through
it: the claim endpoint and the queue's join-and-claim. That is the list of writers in `src/`
today (`grep CLAIMED_BY`). The importer records claims only as history events, and the lapse
sweep writes no claim. Test 12 covers each of them (see "Tests to write").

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
  ranking and does not bound `excluded` ([`src/select.rs:447`][select-l447]), and the JSON face renders each
  excluded item whole ([`src/select.rs:207-209`][select-l207-l209]). A halted answer on a ledger with 2,000 ready
  items is as large as 2,000 whole items, on every poll of every lane. That is the cost.
  **Decision 8** offers the alternative: while halted, `excluded` carries a count for
  `halted` and the items excluded for their own reasons, not one entry per ready item.

`items`, `count`, `stalled` and the item lines do not change. A halt is a ledger fact, not an
item fact. `ledgers` gains `halted: true` on a halted ledger's summary, for the tools that do
read it. It lists only the ledgers the caller may read ([`README.md:313`][README-l313], [`README.md:955`][README-l955]), so the
flag reaches only readers of that ledger (decision 11).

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
| 1 | gonk's layer mirror offers every open, unclaimed item to its peers without reading `next`, and "never reverses a take" (ikigai-gonk `src/mirror.rs` header at `387eab7`) | **Not covered.** A peer takes the offer, the mirror's claim is refused by the ledger, and the peer works an item the ledger refused to claim. The ledger cannot fix it. gonk's build item makes the mirror read the halt and offer nothing while halted; an offer already pending is decision 23 | gonk: `the_mirror_offers_nothing_while_halted`. Here: `a_claim_from_a_mirror_is_refused_while_halted` |
| 2 | A holder's plain re-claim with no `renew=true` renews today ([`README.md:1659`][README-l1659]) | **Allowed.** It takes nothing new. The clause on `Guard::FreeOrMine` applies only to a free item (see "Enforced by the guard") | `a_plain_reclaim_by_the_holder_renews_while_halted` |
| 3 | A join: any `Conflict` from the inner claim falls through and takes a place ([`src/endpoints/wait.rs:1019-1028`][wait-l1019-l1028]), the opposite of "no place is taken" | **Refused, and no place taken.** The join reads the halt first. If the inner claim's `Conflict` is the halt's, the join returns it and does not fall through | `a_join_during_a_halt_takes_no_place` |
| 4 | `settle` runs not only from the release and the `offers` sweep ([`src/endpoints/wait.rs:1419`][wait-l1419]): a join calls it ([`src/endpoints/wait.rs:963`][wait-l963]) and appends `settle_ops` to its batch ([`src/endpoints/wait.rs:1136`][wait-l1136]), a leave appends `settle_ops` to its own batch ([`src/endpoints/wait.rs:1270`][wait-l1270]), the claim calls it before its guard ([`src/endpoints.rs:6861`][endpoints-l6861]), and the release appends `settle_ops` to its own update ("The offer, in the release's own update", [`src/endpoints.rs:7136-7139`][endpoints-l7136-l7139]). A leave during a halt can write an offer, which then runs out, and after the clear the head is removed: the harm "The claim queue" set out to prevent | **`settle` makes and passes no offer while halted.** It carries the same `FILTER NOT EXISTS` clause as the release | `a_leave_during_a_halt_writes_no_offer` (then clear, and the head is still first) |
| 5 | `Queue::effective` synthesizes an offer on any free item with waiters ([`src/endpoints/wait.rs:499-521`][wait-l499-l521]), so `next` and the queue's read show `why: "offered"` during a halt, against "withdrawn" | **`effective` returns none while halted**, so the item shows as halted, not offered | `a_halted_ledger_shows_no_offer`, on `next` and on the queue's read |
| 6 | gonk's kata sync sinks `claim` ([`src/kata.rs:635`][kata-l635]): a `Conflict` fails its run | **Not covered.** gonk's build item makes the sync read the halt and pause, and not fail. The refusal's first words are stable (`{ledger} is halted (halt {n}`) so a sink can tell it from a lost race | gonk: `kata_sync_pauses_on_a_halt` |
| 7 | The lifecycle state compare-and-set (`…:item:{id}:state`, under `write:`) moves an item in flight with no claim | **Allowed, stated.** The move is under `write:` ([`README.md:2580`][README-l2580]) and takes no claim: an in-flight item with no claim is a state the doctor reports as abandoned ([`src/lifecycle.rs:76-78`][lifecycle-l76-l78]). **Decision 20:** refuse a move into a state that starts work. Recommended: no, and say so | `a_state_move_is_allowed_while_halted` |

Four more facts, each in one sentence:

- A lease that runs out during a halt is takeable by nobody until the clear.
- A claim that commits before the halt stands, and its holder renews and hands back.
- `next waiter=` answers the same halted answer: nothing is ready, and the halt's line first.
- The store token every worker holds is raw quad authority where the store's door is open
  ([`README.md:2774-2783`][README-l2774-l2783]), so the `halt:` grant outranks the agents only behind a door rule,
  such as gonk's.

## Agreement with the sibling notes

- **[A run as a resource](run.md).** The merged note records the halt rule as decided
  (decision 4). Both notes refuse a first claim, a takeover, the dispatcher's override and
  a join that claims at once. A drain's allowances apply only when the ledger is not halted.
  The run composes the halt into `run:id:{id}` by reading this note's halt source.
- **[A declared close condition](close-condition.md).** No guard collision. The condition
  checks closes. The proposed readiness work and halted `next` meet in the exclusion list,
  where a halted answer keeps the reasons the readiness work gives. The shipped condition
  also sets the precedent for a patch and for startup preflight (decisions 24 and 25).
- **Still to coordinate.** The spelling of recorded overrides (decision 19) and the pre-build
  checks (decision 21).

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
  list comes from its config and scopes ([`src/web.rs:717-742`][web-l717-l742] in ikigai-gonk), and it reads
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
- **The Agents tab.** It has no per-lane status word to replace: it is a table per ledger
  with a row per holder, and each cell is the count one of seven stored questions answers
  (ikigai-gonk [`src/agents.rs:156`][agents-l156], [`:905-919`][agents-l905-l919] at `387eab7`). The build adds one line above
  the lanes on a halted ledger, `acme is halted: lanes take no new items`, and leaves each
  lane's own row as it is. Lanes still holding claims show those claims as usual.
- **The Stalled tab.** Unchanged. A lease that runs out during a halt is still stalled, and
  the operator still decides what to do about it.

### The starter's worker loop (`tools/worker.py`)

- **`candidates`** reads `halted` from the `next` JSON it already requests. When it is present,
  the loop takes nothing and logs **once per halt number**, not once per poll:
  `halted: acme is halted (halt 3) by ops since 17:45:05.000Z: rotating the deploy key; taking no
  new items until it is cleared`.
- **`saw_ranking`** includes the halt number in what it compares, so a clear counts as a
  change. That alone does **not** wake a sleeping lane: the
  loop sleeps its whole `idle_wait()` after `run_once` (`tools/worker.py`), up to `poll_max`
  (5 minutes), at ikigai-gonk-starter `a88a3c2`; the starter has no release tags, so no older
  starter was read. A lane that went idle on a long halt can
  therefore sit for up to `poll_max` after the clear. **Decision 16** recommends capping a lane's sleep at `poll` while its last answer was
  halted; the alternative is parking on the transition feed.
- **Items in flight continue.** The heartbeat's renewals and the hand-back are allowed, so
  `run` needs no change for them. The stop files stay. They stop this machine's loops, and the
  halt stops every claimant of the ledger.
- **A claim refused by a halt** that lands between `next` and `claim` is a `Conflict`. The
  loop already handles that case as a lost race and moves to the next candidate. The next
  candidate is refused too, so the loop should treat a `Conflict` whose text names the ledger
  as halted as "stop this pass". That is cosmetic, because the loop only wastes a few refused
  claims otherwise.

## Upgrade from older versions

- **`halt` becomes a reserved ledger name** beside `acknowledgment`. After the upgrade,
  `urn:iki:ledger:halt:history` names the default ledger's halt history. Before upgrading,
  check each host with `urn:iki:ledger:ledgers` (decision 21) and rename any ledger named
  `halt` with the shipped update (decision 26). The CHANGELOG entry says so first.
  At boot, preflight refuses a store that still holds that name (decision 25).
  `halt_is_a_reserved_ledger_name` and `a_host_refuses_to_start_on_a_ledger_named_halt`
  pin the reservation and refusal.
- **Additive, so a patch release** (decisions 18 and 24). A store written by an older release
  has no halt node and loads as never halted. Nothing changes until someone halts. Load an
  N-Quads dump from each published tag since the queue's vocabulary (v0.26.4, v0.27.0,
  v0.27.1, v0.27.2, v0.27.3, v0.27.4 and v0.27.6), as
  `tests/fixtures/ledger-0.26.3.nq` was written by its tag. v0.27.6 is the first release with
  conditions. 0.27.5 was not published.
- **An older gonk binary on the same store silently ignores a halt.** gonk links the ledger
  crate, so a binary built against an older ledger serves claims without the halt guard
  on the store a newer host halted. Before relying on a halt, an operator checks that
  every binary serving the store knows about halts. The host cannot detect older writers,
  and the CHANGELOG warns about them.
- **Open decision for the Sink answer.** The close-condition declaring write warns about
  older writers in its answer ([0.27.6 release notes][release-notes]). Should the halt Sink
  likewise warn in its answer that older writers can still claim, in addition to the
  CHANGELOG? Such a warning would describe the risk, not claim to detect older writers.
- **Downgrade, then upgrade again.** After a downgrade the halt triples stay in the graph
  and the older release ignores them (claims go through). After the re-upgrade the halt
  stands again, as it was, with its number and reason. The operator checks `halt` after an
  upgrade. Test 33 uses v0.27.6, the latest published release without the halt guard and
  the first with conditions, to exercise the downgrade across the halt boundary.
- **An older client meeting a halted ledger.**
  - Reading `next` as JSON, it sees an empty `ranking` and goes idle. That is the desired
    behavior with no code change. It ignores the `halted` field it does not know: `NextDocument`
    ([`src/json.rs:721-724`][json-l721-l724]) does not deny unknown fields, and no type in `src/` does
    (`grep -rn deny_unknown_fields src/` finds none), so serde skips it; Python's `dict.get`
    never reads it. It may see an exclusion `why` it does not know
    (`halted`). `docs/plain-face-consumers.md` does not audit `why`, and a consumer does match
    on it: the starter's `tools/gonk.py` tests `entry.get("why") == "blocked"` (ikigai-gonk-starter
    `a88a3c2`). That code ignores a value it does not know, so the conclusion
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
  root can halt from the first day and nobody is recorded. gonk has no operator grant; its own release adds the `halt` flag beside its ladder (decision 12).

## Arguments and answers

| Resource | Verb | Argument | Datatype | Required |
|---|---|---|---|---|
| `halt` | Sink | `content` (the reason) | `xsd:string`, decision 7's bound | required |
| `halt` | Delete | `reason` | `xsd:string`, decision 7's bound | optional; wins over `content` |
| `halt` | Delete | `content` (the reason, from a trailing value or a batch's stdin; empty when typed with no body) | `xsd:string`; blank means no reason | optional |
| `halt` | Delete | `halt` (the number that must stand) | `xsd:integer`, 1 or more | optional |
| `halt:history` | Source | `after` (paged as the transition feed is, [`src/endpoints/transition.rs:344-351`][transition-l344-l351]; an item's history declares no paging) | `xsd:integer`, default 0 | optional |
| `halt:history` | Source | `limit` | `xsd:integer`, default and most 500 | optional |

The faces of the answers:

- **Sink, plain.** `acme is halted (halt 3): …` when it wrote, `acme was already halted
  (halt 3) since …; nothing was written` when it did not. **JSON:** `{schema, ledger,
  outcome, halt, since, by, author, reason, held}` with `outcome` `halted` or
  `already-halted` and `held` the claims still held.
- **Delete, plain.** `acme is no longer halted (halt 3 cleared): …`, or `acme is not halted;
  nothing was cleared`. **JSON:** the same keys with `outcome` `cleared` or `not-halted`.
- **No Turtle on the Sink and the Delete, on purpose.** Their answer is a report of what was
  written, and the state itself is read as Turtle from the `halt` Source and `halt:history`.
- **`halt:history`, plain.** The lines shown in "History". **JSON:** `{schema, ledger, total,
  events: [{n, halt, action, at, by, author, reason}], next}`, `n` read from
  `ledger:haltEventSeq` and `next` the cursor or absent. **Turtle:** the event nodes.

## Tests to write

In `tests/ledger_halt.rs`, over the real kernel and store, as `tests/claim_queue.rs` does,
unless a test names another file. Each test names the edit it must fail on; a test that
passes with that edit made proves nothing.

1. `a_halt_needs_its_own_grant`: `write:`, `close:` and `claim:` are each `Denied` on Sink and
   Delete, the refusal names `urn:cap:ledger:halt:{ledger}`, and `halt:` alone succeeds.
   Fails when `Need::Halt` gains `covered_by: write`.
2. `a_halt_with_no_reason_is_refused_and_writes_nothing`: an empty and a blank `content` are
   each `InvalidArgument`, and the store is unchanged. Fails when the Sink stops trimming
   before its emptiness check.
3. `a_reason_with_a_newline_or_over_the_bound_is_refused`: on the Sink and on the Delete, a
   newline and 201 characters are refused, and 200 is accepted. Fails when the bound is
   removed from either verb.
4. `a_clear_takes_its_reason_from_reason_before_content`: a Delete with both records
   `reason=`; one with an empty `content` and no `reason=` records no reason. Fails when
   `content` takes precedence, or when an empty `content` is recorded as a reason.
5. `a_halt_with_no_principal_is_refused` (decision 2): root's capability is `Denied` on both
   verbs. Fails when the principal check is removed.
6. `a_first_claim_on_a_halted_ledger_is_a_conflict_naming_the_halt`: checks the sentence's
   parts, and that the item is still free and its epoch unchanged. Fails when the clause is
   removed from `claim_update`'s first-claim path.
7. `a_takeover_on_a_halted_ledger_is_refused`: an expired lease stays held by its holder.
   Fails when the clause is removed from `Guard::ExpiredFrom`.
8. `a_claim_already_held_renews_releases_and_hands_back_while_halted`: the epoch is unchanged,
   and a fenced write with the current epoch is accepted. Fails when the clause is applied to
   `Guard::Mine`.
9. `a_plain_reclaim_by_the_holder_renews_while_halted` (path 2). Fails when the clause becomes
   unconditional on `Guard::FreeOrMine`.
10. `a_new_person_hold_is_refused_while_halted` (decision 22). Fails when the clause is
    skipped for `ClaimKind::Person`.
11. `the_guard_holds_against_a_halt_landing_between_read_and_write`: barrier threads, one
    claiming and one halting, over 24 rounds, as [`tests/claim_queue.rs:841-870`][claim_queue-l841-l870] does, with no
    hook; after each round either the claim won and the halt stands over a held item, or the
    claim was refused with the halt sentence, never "claimed by someone who has since
    released it". Fails when the clause is removed from `claim_update` with the cheap read
    kept, and when the post-write check stops reading the halt.
12. `every_claim_path_is_refused_while_halted`: one case per writer of `ledger:claimedBy` (a
    first claim, a takeover, the dispatcher's override, a join that claims at once). Its doc
    comment lists the writers found by `grep CLAIMED_BY src/`. Fails when any one writer
    loses the clause.
13. `a_claim_from_a_mirror_is_refused_while_halted` (path 1): a claim under the grant gonk's
    mirror holds is refused, and the refusal starts `{ledger} is halted (halt {n}`. Fails when
    the clause is removed, or when those first words change.
14. `a_join_during_a_halt_takes_no_place` (path 3): a join on a free item is refused with the
    halt sentence and the queue is unchanged. Fails when the join falls through to taking a
    place on the halt's `Conflict` ([`src/endpoints/wait.rs:1019-1028`][wait-l1019-l1028]).
15. `a_leave_during_a_halt_writes_no_offer` (path 4): then clear, and the head is still first.
    Fails when `settle_ops` ignores the halt.
16. `a_halted_ledger_shows_no_offer` (path 5), on `next` and on the queue's read. Fails when
    `Queue::effective` ignores the halt.
17. `a_halt_withdraws_offers_and_keeps_places`: every standing offer is gone and every
    waiter keeps its place. Fails when the halt's update stops deleting `ledger:offeredTo`.
18. `a_release_during_a_halt_offers_nothing`. Fails when the release's offer clause loses the
    halt.
19. `after_a_clear_the_head_of_the_queue_is_offered_first`. Fails when the first claim after
    the clear skips `Queue::unsettled`'s settle, so whoever asks first takes the item.
20. `a_state_move_is_allowed_while_halted` (path 7, decision 20). Fails when a halt clause is
    added to the state compare-and-set.
21. `next_on_a_halted_ledger_ranks_nothing_and_says_why`: plain, JSON and Turtle; every item
    that would have been ready is `halted`, the other exclusions keep their own reasons, and
    the `halted` field is absent when not halted. Fails when `next` ranks items while halted.
22. `next_with_a_waiter_on_a_halted_ledger_ranks_nothing`. Fails when the `waiter=` path skips
    the halt read.
23. `setting_and_clearing_a_halt_changes_a_cached_next_at_once`. Fails when the halt is
    written by a path that does not cut `next`'s store dependencies.
24. `halt_and_clear_are_recorded_with_who_and_why`: the history in event order, with verified
    and claimed attribution worded as on an item. Fails when the event is written without
    `Attribution::committer`'s terms.
25. `a_second_halt_writes_nothing_and_keeps_the_first_reason`. Fails when the Sink's update
    drops its "no halt stands" guard.
26. `a_clear_of_an_unhalted_ledger_writes_nothing`: it answers `not-halted` and adds no
    event. Fails when the Delete writes a `cleared` event without a halt standing.
27. `two_halts_racing_write_one`: barrier threads over 24 rounds, one halt event and one
    `already-halted` per round. Fails on the same edit as test 25, under a race.
28. `a_clear_naming_an_older_halt_is_a_conflict`. Fails when the `halt=` compare is removed.
29. `halt_history_pages_in_order`, with `limit` and `after`. Fails when paging orders by
    `haltSeq`, which a halt and its clear share.
30. `ledgers_flags_a_halted_ledger_on_its_row`: the halted ledger's row has `halted: true`,
    another's has none, and a caller without `read:` on the halted ledger sees no row for it.
    Fails when the flag is set on every row, or omitted.
31. `an_old_next_reader_reads_a_halted_answer`: the previous release's `NextDocument` type and
    the starter's JSON read (a fixture) parse a halted answer with an empty ranking. Fails
    when `halted` is made a required field or `ranking` is non-empty.
32. `a_store_from_an_older_tag_loads_as_never_halted`: one N-Quads fixture per tag v0.26.4,
    v0.27.0, v0.27.1, v0.27.2, v0.27.3, v0.27.4 and v0.27.6, each written by that tag.
    Fails when the guard treats a missing halt node as halted.
33. `a_halt_survives_a_downgrade_and_a_reupgrade`: with no build flag. The fixture is a halted
    store, served by v0.27.6 for one claim and dumped by it (checked in with the script that
    made it). This is the last published release before the proposed halt and the first
    with conditions. Loaded by the new build, the halt stands with its number and reason,
    and the claim v0.27.6 took stands as held. Fails when loading drops the halt triples it finds.
34. `halt_is_a_reserved_ledger_name`. Fails when `halt` is removed from `ledger::RESERVED`.
35. `a_host_refuses_to_start_on_a_ledger_named_halt` (decision 25). Fails when the startup
    check is removed.
36. `a_claim_through_a_mount_is_refused_while_halted` (decision 17), written first, so it
    fails until the halt exists. Once built, it fails when the owning host's clause is
    removed; if it still fails with the clause in place, a mount does not forward, and
    decision 17's alternative applies.
37. In `tests/faces.rs`, the halt sentences as exact strings, singular and plural
    (`1 claim already held`, `2 claims already held`). Fails when any sentence changes.
38. In ikigai-gonk, `the_mirror_offers_nothing_while_halted` (path 1): the mirror makes no offer
    to a peer while the ledger's `halt` source says halted. Fails when the mirror stops reading
    the halt before it offers.
39. In ikigai-gonk, `the_mirror_withdraws_pending_offers_on_a_halt` (decision 23): an offer
    standing in a layer when the halt lands is withdrawn on the mirror's next pass. Fails when
    the mirror reads the halt only before making an offer, not for those already standing.
40. In ikigai-gonk, `the_dashboard_names_an_unclaimed_take` (decision 23): a peer's take that
    the ledger refused as halted shows on the Dashboard as a sentence naming the item and the
    peer. Fails when the mirror drops the ledger's halt refusal without recording it.
41. In ikigai-gonk, `kata_sync_pauses_on_a_halt` (path 6): the sync's claim, refused with the
    halt's first words, pauses the run and does not fail it. Fails when the sync treats that
    `Conflict` as a failure.

The claim-timing measurement of decision 21 is a measurement, not a test.

## Recommendation

**Build the whole-ledger halt as described,** in one patch release of ikigai-ledger (0.27.7 or
later, decisions 18 and 24) that carries all four parts below
together, so no release ships a partial halt, after the checks of decision 21:

1. **The resources and the grant.** `halt` and `halt:history`, the `halt:` grant covered by
   nothing, the principal check that refuses a halt or a clear with no principal (decision 2),
   the reason's trim and bound (decision 7), the nine vocabulary terms (decision 15), `halt`
   reserved, and a host that refuses to start on a ledger named `halt` (decision 25).
2. **The guard.** The clause in `claim_update` per guard kind, in the release's offer clause
   and in `settle_ops` (every caller of `settle`, path 4); `Queue::effective` returns no offer
   while halted (path 5); the join reads the halt first and takes no place when the inner
   claim's refusal is the halt's (path 3); the post-write check reads the halt. Each with the
   cheap read before it. A new person hold is refused like any claim (decision 22).
3. **The queue's pause.** Withdraw offers on halt; no offers, no passing and no sweep while
   halted (decision 14).
4. **`next` and `ledgers`.** `next`'s halted answer in its three faces with decision 8's shape,
   the `halted` field, `next waiter=` answering the same, and `ledgers`' flag.

Then, in their own repositories: in ikigai-gonk, the Dashboard's halt line and control, the
Agents tab's one line, the `halt` flag beside the ladder (decision 12), the mirror offering
nothing and withdrawing its pending offers while halted (path 1, decision 23), and the kata
sync pausing rather than failing (path 6); in ikigai-gonk-starter, the loop's `halted`
handling, one log line per halt number, and the idle sleep capped at `poll` while halted
(decision 16).

**Do not build a scoped halt.** Splitting work across ledgers is the narrower stop, and it is
already enforced.

## Draft build items

File them only after the owner approves decision 1; this note files nothing. **Not yet
standalone.** A worker reading only the item cannot read this note, its history or the
ledger, and these drafts still point at this note's tests, table and decisions by number.
Each must be rewritten to carry its own repository, branch, files, rules, tests and upgrade
section before it is filed.

1. **ikigai-ledger: the halt resources and grant.** Add `urn:iki:ledger:{ledger}:halt` (Source,
   Sink, Delete) and `…:halt:history` (Source) in `src/endpoints.rs` and a new
   `src/endpoints/halt.rs`; `Need::Halt` and `urn:cap:ledger:halt:{ledger}` with floor
   `urn:cap:ledger:halt:*`, covered by nothing; the nine vocabulary terms in `src/vocabulary.rs` and `src/vocabulary.ttl`;
   `halt` reserved; and the principal check (decision 2). Extend `condition::preflight` to
   refuse a ledger named `halt` (decision 25). Tests 1 to 5, 24 to 29, 32 to 35, and the
   argument table. Version:
   the one patch release of the Recommendation, shared by items 1 to 3. `## Upgrade from
   older versions` in the CHANGELOG: the reserved name, the grant, an older gonk binary
   un-halting, and the downgrade.
2. **ikigai-ledger: the guard.** The clause in `claim_update` by guard kind, in the release's
   offer clause and in `settle`; `Queue::effective` returns none while halted; the join
   reads the halt first; the post-write check reads the halt. Tests 6 to 20 and 36, and the
   claim-timing measurement. Version and upgrade section as in item 1.
3. **ikigai-ledger: `next` and `ledgers`.** The halted answer in `src/select.rs` and its three
   faces, `halted` on `ledgers`, `next waiter=`. Tests 21 to 23, 30 and 31, and 37 (exact strings).
   Version and upgrade section as in item 1.
4. **ikigai-gonk: Dashboard, the halt flag, mirror and kata sync.** The halt line and control, the
   `halt` flag beside the ladder (decision 12), the mirror offering nothing while halted
   (`src/mirror.rs`), the kata sync pausing ([`src/kata.rs:635`][kata-l635]). Tests 38 to 41 and its other
   own tests, and its
   `## Upgrade from older versions`. Call `condition::preflight` at boot before serving.
   Pin: gonk's ledger dependency moves to the release of item 1.
5. **ikigai-gonk-starter: the worker loop.** `candidates` reads `halted`, logs once per halt
   number, caps the idle sleep at `poll` while halted (decision 16), and `tools/gonk.py`
   tolerates the new `why`. Its tests and upgrade section.

## Open questions for the build

- **A bypass for the operator.** Should a caller holding both `halt:{ledger}` and
  `claim:{ledger}` be able to claim during a halt, to run one repair while every agent is
  stopped? The default here is no: the operator works without a claim, or clears the halt.
  Adding a bypass later would be additive (`override=<reason>`, decisions 19 and 27,
  recorded on the claim event).
- **The transition feed.** Should a halt and a clear be feed entries (`halted`, `cleared`) so
  a follower wakes on a clear without polling `next`? Every feed entry today names an item, and
  followers may assume one, so the default is no. A lane already parked on the cut feed (README, "Waiting for
  a held item") hears the halt write as it hears any ledger write. Otherwise it sees the clear
  on its next poll.
- **The doctor.** Should a halt older than some bound be reported as a problem ("halted for 3
  days")? The default is to show it as a fact line and not judge it.

[release]: https://github.com/ikigai-rs/ikigai-ledger/tree/4eb973a02847f552311e78c536e83d7693c06a7a
[release-notes]: https://github.com/ikigai-rs/ikigai-ledger/blob/4eb973a02847f552311e78c536e83d7693c06a7a/CHANGELOG.md#L3-L9
[preflight]: https://github.com/ikigai-rs/ikigai-ledger/blob/4eb973a02847f552311e78c536e83d7693c06a7a/src/condition.rs#L56-L80
[rename]: https://github.com/ikigai-rs/ikigai-ledger/blob/4eb973a02847f552311e78c536e83d7693c06a7a/src/condition/rename_ledger.ru
[released-endpoints]: https://github.com/ikigai-rs/ikigai-ledger/blob/4eb973a02847f552311e78c536e83d7693c06a7a/src/endpoints.rs
[released-select]: https://github.com/ikigai-rs/ikigai-ledger/blob/4eb973a02847f552311e78c536e83d7693c06a7a/src/select.rs
[attribution-l120-l123]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/attribution.rs#L120-L123
[README-l313]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/README.md#L313
[README-l955]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/README.md#L955
[README-l220-l223]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/README.md#L220-L223
[claim-l50-l51]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/claim.rs#L50-L51
[endpoints-l208-l215]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints.rs#L208-L215
[grants-l27-l62]: https://github.com/ikigai-rs/ikigai-gonk/blob/387eab7f8edb472655b563b1f146485087669af6/src/grants.rs#L27-L62
[endpoints-l6458]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints.rs#L6458
[endpoints-l6465]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints.rs#L6465
[endpoints-l6881]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints.rs#L6881
[README-l1659]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/README.md#L1659
[select-l447]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/select.rs#L447
[select-l207-l209]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/select.rs#L207-L209
[wait-l1019-l1028]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints/wait.rs#L1019-L1028
[wait-l1419]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints/wait.rs#L1419
[wait-l963]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints/wait.rs#L963
[wait-l1136]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints/wait.rs#L1136
[wait-l1270]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints/wait.rs#L1270
[endpoints-l6861]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints.rs#L6861
[endpoints-l7136-l7139]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints.rs#L7136-L7139
[wait-l499-l521]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints/wait.rs#L499-L521
[kata-l635]: https://github.com/ikigai-rs/ikigai-gonk/blob/387eab7f8edb472655b563b1f146485087669af6/src/kata.rs#L635
[README-l2580]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/README.md#L2580
[lifecycle-l76-l78]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/lifecycle.rs#L76-L78
[README-l2774-l2783]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/README.md#L2774-L2783
[web-l717-l742]: https://github.com/ikigai-rs/ikigai-gonk/blob/387eab7f8edb472655b563b1f146485087669af6/src/web.rs#L717-L742
[agents-l156]: https://github.com/ikigai-rs/ikigai-gonk/blob/387eab7f8edb472655b563b1f146485087669af6/src/agents.rs#L156
[agents-l905-l919]: https://github.com/ikigai-rs/ikigai-gonk/blob/387eab7f8edb472655b563b1f146485087669af6/src/agents.rs#L905-L919
[json-l721-l724]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/json.rs#L721-L724
[transition-l344-l351]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/src/endpoints/transition.rs#L344-L351
[claim_queue-l841-l870]: https://github.com/ikigai-rs/ikigai-ledger/blob/fc3daa4e02c41b416a12ade1543fe1651ed8f0e8/tests/claim_queue.rs#L841-L870
