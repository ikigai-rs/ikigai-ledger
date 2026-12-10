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
`closeWhen` or reserved `readyWhen`. Extend the existing condition resource with `when=revisit`,
condition nodes `{item}:condition:revisit:{ulid}`, requirements `{condition}:requirement:{n}`,
and the Exists resource `{item}:condition:use:revisit:met`. The reserved `readyWhen` is a hold
that automatically makes an item eligible for `next` when it holds. This item needs a revisit
signal instead: a person or dispatcher must decide whether to resume, even when it holds. Reuse the close condition's labeled requirements,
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
| One same-ledger item closes, or gains a label | Bounded indexed lookup; reuse the existing done requirement where it fits; a label variant awaits the decision below. | On read of the revisit result, from the same ledger snapshot. |
| Count of a bounded linked party set reaches a threshold | A proposed variant aggregates over the declared set; cap party count and query size as close checks do. | On read; benchmark and page candidates before batch evaluation, without truncating the answer. |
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

Expose Source/Sink/Delete for date inspection and maintenance at the singular, keyed
`urn:iki:ledger:{ledger}:item:{id}:revisit` (and the default-ledger short form). Source says
whether deferred and its date or `no date`; Sink replaces the supplied date and Delete removes
it. Use the existing `urn:iki:ledger:{ledger}:item:{id}:condition` Source, Sink and Delete for
the condition, with `when=revisit` selecting that use. Its Source explains the signal and its
`…:condition:use:revisit:met` Exists checks it. No plural or unkeyed resource segments. The eventual plain and JSON item details should
expose the date and signal in words
and structured fields, respectively; follow `ACCESSIBILITY.md` for every new face and refusal.

## Capabilities

| action | grant | why that one |
| --- | --- | --- |
| defer Sink, including `revisit_by` | `write:{ledger}` | Deferral and its date change item state. |
| defer Delete | `write:{ledger}` | Resuming clears the deferral and its metadata. |
| revisit Source; condition Source | `read:{ledger}` | These read the item's data and explanation. |
| revisit Sink or Delete; condition Sink or Delete with `when=revisit` | `write:{ledger}` | These change the date or declared condition. |
| `…:condition:use:revisit:met` Exists | `read:{ledger}` | This reads the signal from the same graph. |
| `items` or `count` with `deferred=due`, `undated`, `triggered`, or `uncheckable` | `read:{ledger}` | These select readable items; multi-ledger reads omit unreadable ledgers. |

Each action also needs the store's corresponding per-graph grants, as in the close-condition
capability table. Referenced same-ledger data is read under that ledger's grant.

## Upgrade from older versions

Old deferred items have no `revisitBy`: Source reports `no date`, `undated` lists them, and
`due` never selects them. This changes the hub script's present behavior: it treats undated
items as due today; the new sweep lists them separately as `undated` for human follow-up.
The hub operator runs a one-time, resumable migration over *all* open deferred items, not just
those carrying the `deferred` label. For each item, inspect its unchanged body, including the
`Chosen now`, `The deferred option`, `Revisit when` and `Check by` sections. Match date lines
with the current script's `^#*\s*Check by:\s*(\d{4}-\d{2}-\d{2})` regex and validate the
calendar date strictly. With exactly one valid date line and no other Check by line, set
`revisitBy` through the defer Sink only if absent; if it already agrees, do nothing. Never
overwrite a different existing date: report the conflict for human review. Re-running is thus
idempotent, and the migration never edits the body, which remains the record. No date, a
malformed date, or two Check by lines (even identical ones) receives no automatic date; report
each item and its reason for review, leaving an absent date under `undated`. Detect malformed
Check by lines separately from the date regex so they cannot be silently missed. Preserve an
existing structured date on these exceptions and report it for review. `Revisit when` remains
prose unless a typed condition can express it; do not infer a condition from prose.

After migration and reader deployment, the hub filing script passes `revisit_by=` for new
deferrals. Its sweep replaces body-date parsing with `deferred=due as_of=YYYY-MM-DD` and a
separate `deferred=undated` query, and reports migration exceptions until resolved. Reconcile
the full item-by-item inventory and both query results before retiring the old scan; retain the
bodies and exception report. Add predicates and shapes without rewriting existing triples.

Old hosts ignore the new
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

## Decisions for Brian

1. **Use explicit `as_of` for date-due reads.** A server clock can stale in cache and a sweep
   introduces missed runs and writes.
2. **Never resume automatically when due.** A due date asks for review, not dispatch.
3. **Use `revisitWhen`, not `readyWhen`.** The latter makes work ready automatically; a revisit
   signal leaves the decision to an authorized actor.
4. **Exclude caller SPARQL and other graphs from the first build.** Fixed same-graph templates
   bound cost, access and cache dependencies.
5. **List undated items separately, never as due.** This makes missing dates visible without
   inventing a deadline.
6. **Decide typed label and count variants before building them.** Their targets, empty sets,
   inclusive comparisons and reversible current-state semantics need a reviewed shape; until
   then retain those triggers as prose.
