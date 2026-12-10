# Deferred work: when to revisit it

Design spike for ledger #4858. **Proposed, pending Brian's acceptance:** this note does not
implement the feature or authorize merging a build. The existing boolean deferral and `next`
contract remain in force until a separately reviewed implementation.

## Observed today

`DeferEndpoint::defer` writes only `ledger:deferred true` (Delete removes it); its optional
`content` is a comment, not structured scheduling data. The shared `items`/`count` filter
parser accepts only `include`, `exclude`, and `only`. `tests/selection.rs` checks that `next`
excludes a deferred item. The vocabulary explicitly rejects a wall-clock-driven readiness
transition because a cached answer has no write to invalidate it. Thus neither a check-by date
nor a wake trigger can be asked of the ledger today; resuming is an explicit write.

## Recommendation: date as input, never as a transition

Add an optional, single-valued `ledger:revisitBy` of type `xsd:date` on the item. Accept a
strict calendar date `revisit_by=YYYY-MM-DD` on the existing defer Sink. It replaces the
previous date if supplied; an omitted argument preserves an existing date, including on a
repeated Sink. Provide an explicit date removal on the revisit resource below. Delete defer
clears the date and condition atomically with the boolean, so a later deferral cannot inherit a
stale trigger. Validate before writing, fence and record the edit as with other writes, and include
the argument in idempotency comparison. A date has no timezone: the dispatcher chooses its
calendar date and supplies it; the ledger does not invent midnight or a server timezone.

Add `deferred=due as_of=YYYY-MM-DD` to the existing `items` filter and its shared `count`
parser. `as_of` is required for `due`, rejected with other modes, and strictly validated.
For a given graph snapshot and input date, date-due means an **open**, deferred item with a
valid `revisitBy <= as_of`, inclusive. It stays deferred and is still excluded by `next` until
an authorized actor explicitly resumes it. Default status is open; reject a conflicting status
for `due` rather than silently changing the definition. Dates without a deferral are ignored.
The cache key must include the normalized `as_of` and all other filters; every ledger graph
read attaches its existing graph-update thread. No hidden clock, implicit today, materialized
`due` flag, or time-dependent expiration belongs in this answer. Same date and unchanged graph
therefore give the same answer; a new day is a different request. Apply filtering before
sorting, totals and pagination, including multi-ledger listings, with `count` matching `items`.
Existing authorization and silent omission of unreadable ledgers still apply.

Alternatives: a server-clock query without an argument can silently stale at midnight; a TTL
only bounds the error and adds timezone and outage questions. A timer or scheduled sweep that
changes the boolean creates write load, missed-run and race semantics, and unexpectedly makes
work dispatchable. Keeping dates only in prose leaves every consumer parsing unstructured text.
The explicit input provides reproducible answers without any of those transitions.

## Wake conditions

Use a separate optional `ledger:revisitWhen` pointing to a `ledger:Condition`; do not overload
`closeWhen` or reserved `readyWhen`. Reuse the close condition's labeled requirements,
conjunction, `minParties`, linked party selection, status/evidence vocabulary and readable
explanations where their meaning matches. It is a *revisit signal*, not permission to close or
resume. In particular, a linked-party requirement can express another item closed **done**;
a generic "closed with any verdict" needs an explicit new status predicate, not a claim that
the existing done rule means any closure. Label appearing on a named item and a count crossing
a threshold need typed requirement variants with explicit target, comparison and threshold;
`partyLabel` alone filters parties and does not assert that a particular label appeared. Specify
empty party sets, inclusive comparisons, and whether the count can fall again in each variant;
recommend current-state comparisons, not irreversible crossing events. Validate declarations,
referenced item access and bounds before storing them.

| Trigger | Cost and recommendation | Evaluation |
|---|---|---|
| One same-ledger item closes, or gains a label | Bounded indexed lookup; fixed typed requirement. | On read of the revisit result, from the same ledger snapshot. |
| Count of a bounded linked party set reaches a threshold | Aggregate over the declared set; cap party count and query size as close checks do. | On read; benchmark and page candidates before batch evaluation, without truncating the answer. |
| Arbitrary ledger ASK | Unbounded query cost, unclear dependencies and potentially sensitive data. Do not accept caller-provided SPARQL in the first build; use reviewed typed templates. | No execution. |
| ASK over another graph | Also requires cross-graph grants, invalidation of every dependency and a failure policy. Defer to a separate design; do not run with the ledger's authority. | No execution. |

A same-graph condition is evaluated on read, not during every write: a write can affect many
conditions, and fan-out or a missed sweep must not determine truth. It is not evaluated by
`next`. Graph writes invalidate the relevant cached read. Return **met**, **not met**, or
**cannot check** with a reason (including bound, malformed/unknown requirement, or denied
access); failure must never be reported as false or true. A date-due result remains visible
when its condition cannot be checked. Expose the two signals separately: either the date is due
or the condition is met warrants review; neither automatically resumes work. A false condition
must not suppress a check-by date. Unknown or inaccessible data must not leak another graph's
contents. A future external-graph design must specify grants, snapshot consistency, bounded
execution, dependency threads, and failures before enabling it.

## Dispatcher surface and names

The dispatcher already reads `items`: make its existing sweep ask `deferred=due` with an
explicit date, and use the same listing for dashboards. For condition signals, extend that
existing sweep with a separately specified `deferred=triggered` filter, also supported by
`count`; it selects met conditions only, while a companion `deferred=uncheckable` query
surfaces errors. No `as_of` is needed for those two graph-only queries. Keep date and
condition results separately attributable so the dispatcher can deduplicate them and explain
why each needs review. Page deterministically and do not silently drop uncheckable candidates.
The sweep also asks `deferred=undated` to find open deferred items without a date; it is not a
synonym for due. These filters inherit normal ledger grants, sorting, pagination and totals.

Expose Source/Sink/Delete for date and condition inspection and maintenance at the singular,
keyed `urn:iki:ledger:item:{id}:revisit` (and the existing ledger-qualified form). Source says
whether deferred, its date or `no date`, and the condition's state and explanation; Sink
replaces an explicitly supplied date or condition, and Delete requires an explicit choice of
which to remove. All changes use the existing write grant and graph grant; reads use the read
grant. Put condition and requirement identifiers below the item, for example
`{item}:revisit:condition` and `{item}:revisit:requirement:{n}`. No plural or unkeyed resource
segments. The eventual plain and JSON item details should expose the date and signal in words
and structured fields, respectively; follow `ACCESSIBILITY.md` for every new face and refusal.

## Upgrade and build gates

Old deferred items have no `revisitBy`: Source reports `no date`, `undated` lists them, and
`due` never selects them. No migration or body parsing is required; the hub can add dates after
review. Add predicates and shapes without rewriting existing triples. Old hosts ignore the new
predicates but cannot surface them; deploy upgraded readers before relying on the sweep. A
mixed-version writer can resume without clearing the added data: upgraded reads must ignore
stale metadata whenever the boolean is absent, and operators must avoid old writers until all
are upgraded. On a new deferral after such a resume, explicitly clear orphaned metadata before
setting new inputs. Malformed or multiply valued dates are reported as uncheckable, not due;
they are distinct from an absent date. Imported dates and concurrent edits need the same atomic
and epoch protections as other ledger writes.

After acceptance, tests must cover date boundaries and invalid dates; old, absent, malformed
and orphaned values; repeat defer, date removal, resume and re-defer; due plus condition OR
semantics; met/not met/uncheckable and bounds; cache hits for identical inputs, misses for
changed dates and invalidation on relevant writes; `next` remaining unchanged; permissions,
multi-ledger filtering, sorting, paging and count parity; replay, concurrency and mixed-version
behavior. Test accessible plain and JSON faces and refusals, and measure the bounded condition
query at realistic scale. CI should run these checks; manual assistive-technology checks must be
reported as blocked unless actually performed.
