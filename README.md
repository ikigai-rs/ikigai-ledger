# ikigai-ledger

**The work ledger for [ikigai](https://github.com/ikigai-rs)**: items, comments, labels,
links and claims as RDF in a durable store — with view, query, append, comment, close and
delete as capability-gated resources, and **`urn:iki:ledger:next`**, which answers *what
should I do next* as a resource rather than as a sort order.

A ledger is **named**, and the name is part of the IRI: `urn:iki:ledger:acme:append` is a
different resource from `urn:iki:ledger:bosatsu:append`, backed by a different named graph
and gated by a different capability. Omit the segment and you address the ledger called
`default`.

```text
$ sink urn:iki:ledger:append <<< "Wire the ledger into the embedded host

It needs urn:iki:store:* bound in the same kernel."
#1 urn:iki:ledger:default:item:01m2h5t1z80m3b2f

$ sink urn:iki:ledger:append priority=0 labels=core <<< "Publish ikigai-store 0.2.1"
#2 urn:iki:ledger:default:item:01m2h5tcq09zs3r3

$ sink urn:iki:ledger:link item=#2 type=blocks <<< "#1"
linked #2 blocks #1

$ source urn:iki:ledger:next
 1.    #2  open    priority 0  Publish ikigai-store 0.2.1  [core]
    p0 — priority 0; last updated 2026-09-15T00:00:04.000Z

policy: priority-recency (weighs priority, recency, number)
ready: 1   excluded: 1
  not #1: blocked by #2

$ sink urn:iki:ledger:acme:append <<< "Their Q4 migration"
acme#1 urn:iki:ledger:acme:item:01m2h6b41k0we8r2

$ source urn:iki:ledger:ledgers
default                       2 open      2 total  urn:iki:ledger:graph:default
acme                          1 open      1 total  urn:iki:ledger:graph:acme

2 ledger(s)
```

## Daily counts and legacy close times

`urn:iki:ledger:{name}:counts` (bare `urn:iki:ledger:counts` means `default`)
serves `text/csv` by default and `text/turtle` with `as=text/turtle`:

```text
$ source urn:iki:ledger:acme:counts days=3
date,open,closed
2026-10-27,12,5
2026-10-28,10,8
2026-10-29,11,8
```

Each UTC date runs from the first filed item
through today; `days=N` keeps only the most recent N calendar days, for positive N.
An empty ledger returns only the CSV header (an empty Turtle graph). A same-day close
counts as closed that day. `all = open + closed`: only items filed by that day count.
Today's row is provisional. Turtle has one `ledger:DailyCounts` observation per day at
`urn:iki:ledger:{name}:counts:YYYY-MM-DD`, with `ledger:date`, `ledger:openCount` and
`ledger:closedCount`, and no blank nodes.

Close now records `ledger:closedAt` from the kernel clock beside its reason. Editing an
already closed verdict preserves the original close time. Reopen removes the item's
`closedAt` and `closedAtSource`; dated `ledger:StatusEvent` nodes retain close/reopen
history, including the backfill provenance. Events carry `onItem`, `status`,
`dcterms:created` and `eventSequence` (ordering transitions at the same millisecond).
Deleting/archiving/purging an item includes its events. The series describes the current
ledger graph: deleted items leave the series, just as they leave the ledger's listing.

Counts requires `urn:cap:ledger:read:{name}` and the same graph-read grant as `items`.
Reads are cached under the store's write threads; a write invalidates the answer and
the next read recomputes it. The cache also expires at the next UTC midnight, so an idle
ledger still extends through today. This is the graph's dated history projected onto the
current UTC date range; it does not scan comments or guess close dates on a read.

### Explicit one-time backfill (never at startup)

Old closed items have no reliable close timestamp. Counts refuses them until the operator
runs `backfill-closed-at`, under `urn:cap:ledger:write:{name}` and that
ledger's store graph read/write grants. To date every undated closed item in one command:

```text
$ sink urn:iki:ledger:backfill-closed-at <<< all
$ sink urn:iki:ledger:acme:backfill-closed-at <<< all
```

`content=all` uses each item's `updated` (`dcterms:modified`) as its estimated
`closedAt`, marks the item and close event `closedAtSource "backfill"`, and reports
`backfilled N items`. A second run reports `backfilled 0 items (unchanged)` and writes
nothing. Existing close dates (including dates selected by the per-item command) and
open items are left alone; `updated` is never changed. The command validates all candidate
timestamps before writing; missing, unreadable, multiple or pre-filing dates abort the
command without changes. Items concurrently edited, dated, reopened or deleted are
skipped by the write guard and excluded from the reported count; rerun to pick up
remaining undated closes. Writes use bounded batches to stay below the store's SPARQL
size limit; if a later store request fails, earlier batches remain dated and rerunning
safely completes the migration. A `comment` argument with `all` is refused.

For a reviewed per-item estimate, inspect the item's comments first. When its close
posted a comment, supply **that close's own comment IRI**, not a later comment:

```text
$ sink urn:iki:ledger:backfill-closed-at comment=urn:iki:ledger:default:comment:THE_CLOSE_COMMENT <<< '#12'
$ sink urn:iki:ledger:acme:backfill-closed-at <<< 'acme#7'
```

The per-item form without `comment` is for a close with no comment: it uses the item's `updated`
(`dcterms:modified`). Legacy comments have no originating-action marker, so the command
cannot identify the close's own comment automatically; the operator supplies that
association. There is no `prefer=last-comment` mode: the newest comment can be an
unrelated note or edit after the close, so that heuristic cannot identify a closing
comment reliably. It checks that the supplied comment belongs to the item and has a readable
time. Both paths write `ledger:closedAtSource "backfill"` on the item and its close event,
leave `updated` untouched, and preserve any existing `closedAt` on reruns. Open items,
invalid timestamps, and comments on another item are refused. No migration runs merely
by binding the space or reading counts.

These values are **estimates**, even when a closing note exists. Turtle observations
through the latest estimated backfilled close day carry `closedAtSource "backfill"`,
so a chart can label that historical interval approximate. Item and event markers retain
the provenance too; CSV intentionally retains exactly its three columns. Record the
migration date with the deployment to label the interval “approximate before <migration date>”. Close/reopen history before
this release cannot be recovered from legacy snapshots: backfill assumes an item was
open from filing until its estimated current close. An item already reopened before the
migration is treated as open throughout its legacy history. New transitions retain the
history needed to avoid that limitation going forward.

## Why an RDF ledger and not a table

Because the questions people actually ask cross tools. *What is open against this file?*
*Which review findings on which commits are still unresolved, by author, across repos?*
Those are joins between an issue, a commit, a PR, a review and an annotation — five things
that live in five databases everywhere else, and in **one graph** here, joined by resource
IRIs. `ledger:about <urn:repo:file:…>` is the whole trick, and it is why an item can be
filed *against* something rather than merely mentioning it.

The corollary: there is **no query endpoint in this crate**. Query is
`urn:iki:store:graph-select` over one ledger's graph — or `urn:iki:store:select` over the
whole dataset, for a caller a host has given the whole dataset. Eight typed SPARQL forms,
already capability-gated, already conformance-walked. A second query surface would be a
second thing to secure and a second thing to get wrong.

```sparql
# what is open against this file, in every ledger at once, with who filed it
SELECT ?ledger ?number ?title ?author WHERE {
  GRAPH ?ledger {
    ?item ledger:about <urn:repo:file:ikigai-cli/src/main.rs> ;
          ledger:status ledger:open ;
          ledger:number ?number ;
          dcterms:title ?title .
    OPTIONAL { ?item ledger:author ?author }
  }
}
```

Name the graph (`GRAPH <urn:iki:ledger:graph:acme>`) to ask one ledger, or bind it as a
variable to ask across them — which is the second reason a ledger is a named graph rather
than a column: partitioning by graph costs nothing when you want the whole picture.

"The oldest open items" is a question about when each claim AROSE, which is not when it
was filed: a migration files hundreds of items in minutes. `append raised=YYYY-MM-DD`
records the first as `ledger:raised` (an `xsd:date`) beside `dcterms:created`, and an item
filed without it was raised when it was filed (ledger #240):

```sparql
# the oldest open items in one ledger, oldest claim first
SELECT ?number ?title WHERE {
  GRAPH <urn:iki:ledger:graph:default> {
    ?item a ledger:Item ; ledger:number ?number ; dcterms:title ?title ;
          ledger:status ledger:open ; dcterms:created ?created .
    OPTIONAL { ?item ledger:raised ?raised }
  }
}
ORDER BY COALESCE(STR(?raised), STR(?created))
```

⚠ Order by the lexical forms, not the typed values. SPARQL 1.1 does not define comparing an
`xsd:date` with an `xsd:dateTime`, and the store's evaluator (oxigraph 0.5.14 and later) orders
the two kinds apart, every date before every date-time. The lexical forms (`2026-07-21`,
`2026-09-16T02:03:13.608Z`) sort correctly as strings, so `STR` on both sides orders a claim by
when it arose on every engine; `tests/raised.rs` pins it, with a claim raised after everything
was filed.

## Composition: this crate owns no bytes

Every read here is a SPARQL query issued at `urn:iki:store:graph-select`, and every write is
a SPARQL UPDATE at `urn:iki:store:graph-update` — the **narrow** doors, each naming one
ledger's graph and gated by a grant for that graph.
[`ikigai-store`](https://crates.io/crates/ikigai-store) (**0.3.0 or later**: the doors
arrived in 0.2.2, 0.2.10 is where they stopped being network egress (see "SPARQL never
leaves the process" below), and 0.2.21 is where a query inside every bound stopped planning
uncancellably for minutes) owns the dataset, the write lock and the golden threads; this
module owns the **domain**.

```rust
let store = DurableStore::open(&StoreConfig::load(Some("gonk"))?.path)?;  // owned
let space = Fallback::new(vec![
    Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
    Arc::new(ikigai_ledger::space()),
]);
let kernel = Kernel::new(Arc::new(space)).with_clock(Arc::new(SystemClock));
```

`space()` names itself `urn:iki:space:ledger` (`ikigai_ledger::SPACE_ID`); `space_with(…)` and
`space_with_policies(…)` claim no name, because the host chose their doors and names them.

Three things a host must know, each of which is a real failure otherwise:

- **The ledger is inert without a store space in the same kernel.** Resolving a ledger IRI
  then fails with a sentence naming `urn:iki:store:*` and what to bind — not the kernel's
  generic "no endpoint".
- **`DurableStore::open`, never `open_shared`.** The shared constructor hands out the raw
  handle and makes every read `Expiry::Always` for the life of the store; owned reads are
  cacheable under the store's write threads, and this module's reads inherit that.
- **A kernel with no clock cannot write here.** Every item, comment, claim and tombstone is
  stamped, and an entry without a timestamp is not a ledger entry — so the write is
  refused rather than made unstamped.

⚠ **One writer per directory, across processes.** RocksDB enforces it with a lock file, so
one process owns the ledger and a second is refused with a legible `Unavailable` naming the
path. That is fine for one operator today; a second reaches the data **over the wire**
(IPC, QUIC, mount-over-wire), which is the ikigai answer and needs nothing new here.

## The resources

Everything below takes a `{ledger}` segment, and the segment may be omitted for the ledger
called `default`. The capability column names the grant for **that** ledger.

| resource | verbs | what it does | capability |
| --- | --- | --- | --- |
| `…:{ledger}:items` | Source | the list, filtered | `read:{ledger}` |
| `…:{ledger}:counts` | Source | daily open/closed history, CSV or Turtle | `read:{ledger}` |
| `…:{ledger}:backfill-closed-at` | Sink | explicitly migrate one or all legacy close times | `write:{ledger}` |
| `…:{ledger}:count` | Source | how many items the same filter admits, and nothing else | `read:{ledger}` |
| `…:{ledger}:item:{id}` | Source · Sink · Delete · Exists | one item, edit it, delete it | `read` / `write` / `delete` of `{ledger}` |
| `…:{ledger}:append` | Sink | file a new item | `write:{ledger}` |
| `…:{ledger}:comment` | Source · Sink | a page of one item's comments, newest first / append a comment, optionally under your own key | `read:{ledger}` / `comment:{ledger}` or `write:{ledger}` |
| `…:{ledger}:decision` | Sink | record a decision as a typed comment | `comment:{ledger}` or `write:{ledger}` |
| `…:{ledger}:note` | Sink | a dispatch note to the holder of the item's current claim, at exactly the epoch named | `close:{ledger}` or `write:{ledger}`, with a principal |
| `…:{ledger}:item:{id}:notes` | Source | the dispatch notes to the caller's current claim, oldest first | `read:{ledger}`, acting as the claim's principal |
| `…:{ledger}:close` | Sink | close with a reason and any evidence, releasing any claim | `close:{ledger}` or `write:{ledger}` |
| `…:{ledger}:reopen` | Sink | undo a close | `close:{ledger}` or `write:{ledger}` |
| `…:{ledger}:claim` | Source | whether a claim epoch is still current on an item | `read:{ledger}` |
| `…:{ledger}:claim` | Sink · Delete | take it (optionally on a lease) / hand it back / take over an expired lease | `claim:{ledger}` or `write:{ledger}` |
| `…:{ledger}:defer` | Sink · Delete | not now / now again | `write:{ledger}` |
| `…:{ledger}:link` | Sink · Delete | blocks / parent / related / caused-by | `write:{ledger}` |
| `…:{ledger}:label` | Sink · Delete | tag / untag | `write:{ledger}` |
| `…:{ledger}:purge` | Delete | destroy, leaving a tombstone | `purge:{ledger}` |
| `…:{ledger}:next` | Source | the ready set, ranked | `read:{ledger}` |
| `…:{ledger}:doctor` | Source | what is structurally wrong, every problem at once; repairs nothing | `read:{ledger}` |
| `…:{ledger}:stalled` | Source | the open items held on a lease that has run out and not handed back, oldest lapse first | `read:{ledger}` |
| `…:{ledger}:lapse` | Sink | the dispatcher's sweep: record each lapse once in its item's history, and add the ledger's route label if the host set one; releases nothing | `close:{ledger}` or `write:{ledger}` |
| `…:{ledger}:wait:item:{id}` | Source | the item's claim queue: the live waiters in order (place, waiter and principal, when each asked, when each place lapses) and the standing offer | `read:{ledger}` |
| `…:{ledger}:wait:item:{id}` | Sink · Delete | join or renew a place (`content=<holder> ttl=3m poll=120s`); a free item nobody else is offered is claimed at once / leave (`from=<holder>`), with a release's principal rules | `claim:{ledger}` or `write:{ledger}` |
| `…:{ledger}:offers` | Sink | the dispatcher's sweep of the claim queues: remove lapsed places and pass on offers nobody took, in bounded batches; claims and releases nothing | `close:{ledger}` or `write:{ledger}` |
| `…:{ledger}:sweep-replays` | Sink | remove one bounded batch of expired request receipts from each of the live and deleted graphs | `write:{ledger}`, plus store read and write grants for both graphs |
| `…:{ledger}:item:{id}:state` | Source · Sink | the one lifecycle state; a compare-and-set transition | `read` / `write` of `{ledger}` |
| `…:{ledger}:item:{id}:state:{value}` | Exists | is it in that state? | `read:{ledger}` |
| `…:{ledger}:item:{id}:holder:{holder}` | Exists | is it held by that holder? | `read:{ledger}` |
| `…:{ledger}:item:{id}:closed` | Exists | is it closed? | `read:{ledger}` |
| `…:{ledger}:item:{id}:about` | Sink · Delete | add / remove what it is about, title and body untouched | `about:{ledger}` or `write:{ledger}` |
| `…:{ledger}:sessions` | Source | every session summary in the ledger, newest first, paged; item ids only | `summaries:{ledger}` or `read:{ledger}` |
| `…:{ledger}:sessions` | Sink | `plan` or `move` the summaries an earlier version left in the ledger graph into the session graph | `write:{ledger}` |
| `…:{ledger}:item:{id}:history` | Source | every event on the item, in commit order, with what each edit changed | `read:{ledger}` |
| `…:{ledger}:item:{id}:condition` | Source · Sink · Delete | the item's close, ready and revisit conditions / declare or remove one (`when=close`, `ready`, or `revisit`, Turtle to declare) | `read:{ledger}` / `write:{ledger}` / `write:{ledger}` |
| `…:{ledger}:item:{id}:condition:use:{use}:met` | Exists | whether the named close, ready or revisit condition holds now; an uncheckable revisit condition is refused | `read:{ledger}` |
| `…:{ledger}:acknowledgment` | Sink | a principal party's part of a condition, or its withdrawal | `comment:{ledger}` or `write:{ledger}`, with a principal the requirement lists |
| `…:{ledger}:item:{id}:revisit` | Source · Sink · Delete | whether deferred, its revisit date or `no date`, and its revisit condition's signal / replace the date (`content=YYYY-MM-DD`) / remove it | `read:{ledger}` / `write:{ledger}` / `write:{ledger}` |
| `…:{ledger}:item:{id}:condition:use:close:stuck` | Exists | whether the close condition cannot be met as things stand | `read:{ledger}` |
| `urn:iki:ledger:evidence-kind:name:{name}` | Source · Exists | an evidence kind this host registers: its label and IRI pattern | any `read:*` |
| `…:{ledger}:history` | Sink | an import principal's past claim, release, edit and status events for one item; history only | `write:{ledger}`, and enrolled as `ledger:Importer` |
| `urn:iki:ledger:ledgers` | Source | which ledgers exist | any `read:*` |
| `urn:iki:ledger:policy:{name}` | Source · Exists | what a policy weighs | any `read:*` |
| `urn:iki:ledger:lifecycle:{name}` | Source · Exists | the legal states, in order | any `read:*` |
| `urn:iki:alias:scheme:{scheme}` | Source · Sink | who owns a scheme / register it (0.15.0, `alias::space()`) | `urn:cap:alias:scheme:{scheme}` to register |
| `urn:iki:alias:scheme:{scheme}:value:{value}` | Source · Sink · Delete | which item an alias names / give it / remove it | the scheme's owner, and `alias:{ledger}` or `write:{ledger}` to give |

The two `urn:iki:alias:` rows are a separate space, `ikigai_ledger::alias::space()`, which a host
binds beside this one; see "Aliases" below.

The last three carry no ledger segment because neither is a ledger's own state: the
inventory spans them, and a policy is a property of the host's configuration. **The
capability column is only half the grant** — every row but the last also needs the store's
per-graph token for that ledger; see "What is enforced, and where" for the whole list.
`urn:iki:ledger:policy:{name}` and `urn:iki:ledger:lifecycle:{name}` are the exceptions that
need no store grant at all: each is configuration the host registered at boot, and nothing
about it is in the graph.

Every read serves `text/plain` (the default — a line per item, greppable) and
`text/turtle` (the graph); `ledgers`, `items`, `item:{id}` and `next` also serve `application/json`,
and so do the answers of `append`, `comment`, `close` and `link` — see "The JSON face"
below. `count` is the exception: a number is not a graph, so it serves `text/plain` (the bare
number, which pipes) and `application/json`, and no Turtle. An `as=` this module cannot
answer in is **refused**, never substituted.

## A close condition: what done requires

Some work is done only when several parties have each done their part: a change lands in a
shared library, each repository that depends on it moves its pin and reports its own CI run,
and only then is the change done. An item can say so itself (ledger #4825; the design is
`docs/design/close-condition.md`), and `close reason=done` checks it inside its own update,
refusing with `Conflict` and writing nothing while it does not hold.

> ⚠ **The ledger checks who acknowledged and the FORM of the evidence, never what the evidence
> says.** An evidence kind is an IRI pattern: a merge commit cannot be told from any other
> commit by its IRI, and a CI run's IRI does not say the run was green. That it passed is what
> the party asserts, and the verified committer is who is accountable for it. A host that needs
> the run to have passed checks it before the party closes or acknowledges.

> ⚠ **Upgrade every host that writes a ledger before declaring the first condition there.** A
> host on an older release ignores the condition and closes over it; the doctor's
> `condition-closed-unmet` lists what closed that way.

A host registers the evidence kinds a condition may name, as it registers policies. The crate
offers three and registers none by default:

```rust,ignore
use ikigai_ledger::{condition::shipped_evidence_kinds, space_with, SpaceConfig};
let space = space_with(SpaceConfig::default().evidence_kinds(shipped_evidence_kinds()));
// At boot, before serving: refuse a store that holds a ledger named `acknowledgment`.
ikigai_ledger::condition::preflight(&kernel).await?;
```

The release case. `#12` changes the contract; `#14`, `#15` and `#16` move each dependent
repository's pin, each a `parent`-child of `#12` labeled `pin-move`; and the library's owner
signs off. The dispatcher who files `#12` declares, under `write:{ledger}`:

```text
$ sink urn:iki:ledger:item:12:condition <<'EOF'
@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ;
   ledger:requires [ rdfs:label "each dependent repository moves its pin" ;
                     ledger:partyLink ledger:parent ; ledger:partyLabel "pin-move" ;
                     ledger:minParties 3 ;
                     ledger:evidenceKind kind:github-pull, kind:github-actions-run ] ,
                   [ rdfs:label "the library's owner signs off" ;
                     ledger:partyPrincipal <urn:iki:host:gonk:client:owner> ] .
EOF
declared a close condition on #12 with 2 requirements (urn:iki:ledger:default:item:…:condition:close:…); a host older than 0.27.6 writing this ledger will close it without checking
```

Each pin move's dispatcher closes its item with its evidence, as it already does; that close is
the party's part. The owner acknowledges under the comment grant, and only the principal the
requirement lists counts:

```text
$ sink urn:iki:ledger:acknowledgment item=12 requirement=2 evidence=https://github.com/acme/lib/pull/88 <<< "Signed off for the 2.0 contract."
acknowledged #12 for "the library's owner signs off" as urn:iki:host:gonk:client:owner: nothing more is needed from this party
$ source urn:iki:ledger:item:12:condition
#12: close condition is waiting; 1 of 2 requirements met. No ready condition.
requirement 1, each dependent repository moves its pin: not met; 1 of 3 parties done.
  #14 Move web's pin: done, with a pull request and a CI run.
  #15 Move cli's pin: open (waiting).
  #16 Move docs' pin: closed done, but without a CI run (needs a person).
requirement 2, the library's owner signs off: met; 1 of 1 party done.
  urn:iki:host:gonk:client:owner: acknowledged at 2026-12-06T18:20:00.000Z.
$ sink urn:iki:ledger:close item=12
#12 was not closed: its close condition is not met. Each dependent repository moves its pin: #15 is open; #16 is closed done without a CI run. Nothing was written. Read urn:iki:ledger:item:12:condition for what is missing, or send the close again with override= and the reason.
```

A condition is **met** when nothing is missing, **waiting** when any missing row is
`waiting`, and **stuck** when every missing row is `needs-a-person`. For instance, an open
party or a signer with more evidence to send is waiting. A party closed without the required
evidence, a withdrawn acknowledgment that has not been replaced, or a close that this ledger
cannot read needs a person.

In the example, #12 is waiting while #15 is open. If #15 closes done with its evidence
and #16 still has no CI run, the first line becomes:

```text
#12: close condition cannot be met as things stand; 1 of 2 requirements met. No ready condition.
```

Stuck means **as things stand**. Reopening #16 makes #12 waiting again, and closing #16
with its evidence makes #12 met. The JSON face has `close.state` and `class` on each entry
in `close.missing`. Turtle uses `ledger:conditionState` and `ledger:missingClass`.
`…:condition:use:close:stuck` is an Exists read under the same grant as `…:met`.

The doctor lists open items with this condition under `condition-stuck`. Its remedy points
to fixing the party, removing or declaring the condition again, or closing with a reason
when an override is allowed. The `ledgers` inventory counts those open items per readable
ledger as `condition_stuck` in JSON and `ledger:conditionStuckCount` in Turtle. Nothing is
written by these reads, and a stuck condition does not change how a close is refused.

- **Only `done` is governed.** `wontfix`, `duplicate`, `superseded` and `audit-no-change` close as
  before. A close of an item already closed joins its evidence and checks nothing.
- **`override=<reason>`** closes over an unmet condition under the close grant and records, on
  the status event, `ledger:overrodeCondition`, `ledger:overrideReason` and one
  `ledger:overrodeMissing` per party still missing. It is refused when the condition holds, when
  the reason is empty, and when the condition says `ledger:overridable false`.
- **Withdrawing**: `sink …:acknowledgment item=12 withdraw=<acknowledgment IRI>`, by its maker
  only. Declaring again mints new requirement IRIs, so older acknowledgments stop counting and
  stay as comments.
- **A party in another ledger is read through its mirror** (0.27.9, ledger #5136). A
  `parent` or `blocks` link from another ledger leaves a `ledger:Mirror` here, and from 0.27.9
  that mirror (`ledger:mirrorFormat 2`) carries the subject's standing close reason
  (`ledger:subjectClosedReason`) and its evidence IRIs (`ledger:subjectEvidence`). The party
  has done its part when the mirrored close is `done` and carries evidence of each required
  kind, exactly as a party here. **A reader of this ledger sees a linked party's close reason
  and evidence IRIs**, on the condition's faces and in the graph: admitting the link admits
  them, as it already admitted whether the party is open. Nothing else of the other item (its
  title, body, comments or labels) is mirrored. A mirror an older release wrote carries
  neither, so its party stays missing (`… is in the ledger cli, and its mirror here was
  written by an older release, with no close reason or evidence; link it again from cli to
  refresh the mirror`); the subject's next close, reopen or link rewrites it in one update. A
  `related` edge into another ledger has no mirror, so its party still counts as missing (`…
  is in the ledger cli; its close evidence is not mirrored here`). A close that finds the item
  already closed (a verdict edit or an evidence join) records an edit event, so the item's
  event count, and with it `mirrorVersion`, moves and the later of two such closes always
  wins the mirror.
- **The check** is one published SPARQL template, `src/condition/missing.rq`: run
  `src/condition/lists.rq` for the item first, fill `$GRAPH`, `$ITEM`, `$KINDS` and each list,
  and run it through `urn:iki:store:graph-select` to audit the ledger's answer. The lists keep a
  close's check in proportion to its item and its parties: measured, 18 quads plus 10 for each
  item party of the store's copy bound (250,000 quads by default). But the check also lists the
  parties in its own text, about 934 bytes each, and a checked close holds the store's write
  for longer than in proportion to its parties (0.1 s to 0.4 s at 100, 0.6 s to 1.6 s at 200, 4 s to 6 s at 600, 7 s to 19 s
  from 1,000). So the ledger bounds the check at 128 KiB by default: **a condition checks up to 120
  parties** (measured in a release build, `tests/close_condition_query_bound.rs`; a close at 120
  holds the write about half a second). `SpaceConfig::condition_query_bytes` raises it up to
  the store's own limit of 1 MiB, about 1,100 parties, or lowers it. ⚠ Past about 1,000 parties a raised bound meets the store's own query time
  budget (5 s): the read of the check can be refused as the store's `OverBudget`, in the store's
  words; an acknowledgment, which reads before it writes, then wrote nothing, while `met` and
  the close landed (measured). Keep the default unless the store's budget is raised too. Past the bound the ledger answers
  in its own words, with nothing written: the item's detail says `close condition: cannot be
  checked, because …`, and the condition's faces, `met`, an acknowledgment and the close are
  refused, naming the bound in bytes. These byte bounds govern the close check; ready reads
  use the same rules without embedding the party IRIs in the query text.

## A ready condition: when to offer an item

Declare Turtle on `urn:iki:ledger:{ledger}:item:{id}:condition` with `when=ready`. It
uses the same requirements as a close condition, but does not take `ledger:overridable`.
Declaring again replaces only the ready condition. Delete the resource with `when=ready` to
remove it. The condition resource shows both uses and
`…:condition:use:ready:met` (Exists) answers whether the ready condition holds.

`next` leaves an open item out while its ready condition is unmet. The item's detail
names what is missing. `next` shows the first missing row in words and as `missing` in JSON
with `why: "ready-condition"`. The inventory's `ready` count (`ledger:readyCount` in Turtle)
matches unfiltered `next` before ranking and limiting. An item can also have a `blocks` link,
which keeps its own reason. A cycle through either kind of dependency is named instead of
returning an empty ready set. `items without=blocked` is unchanged: an unmet ready
condition does not remove an item from that listing.
A first `claim item=…` also checks the ready condition and refuses with `Conflict` when it is
unmet, naming what is missing. A holder can renew an existing claim even if readiness later
changes. To start early on purpose, send `early=true` with the same claim grant. Only a claim
that bypasses an unmet ready condition records `ledger:claimedEarly true`. The item's history
shows that early start. All other claim rules still apply. Closing the item does not check its
ready condition.

**Wait for one item to close.** If #1 deploys a release and #2 publishes it, use a
`blocks` link. Closing #2 releases #1, without requiring any particular reason or evidence.
Use a ready condition for what a blocks link cannot say. The worked test is
`one_item_to_close_is_still_a_blocks_link` in `tests/ready_condition.rs`.

```sh
sink urn:iki:ledger:link item=2 content=1 type=blocks
source urn:iki:ledger:next
# not #1: blocked by #2
sink urn:iki:ledger:close item=2
source urn:iki:ledger:next
# #1 can now be offered.
```

**Wait for each pin move to close with a CI run.** Declare this on the rollout, #1,
with `sink urn:iki:ledger:item:1:condition when=ready` and the Turtle as content.
The host must register the `github-actions-run` kind. The worked test is
`labeled_children_join_the_set_and_each_needs_standing_close_evidence`.

```turtle
@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .

[] a ledger:Condition ;
   ledger:requires [
       rdfs:label "each pin move has a CI run" ;
       ledger:partyLink ledger:parent ;
       ledger:partyLabel "pin-move" ;
       ledger:minParties 2 ;
       ledger:evidenceKind kind:github-actions-run
   ] .
```

File #2 and #3 with `labels=pin-move`, and link each with
`sink urn:iki:ledger:link item=2 content=1 type=parent` (then `item=3`).
Close each `done` with its own run, for example
`sink urn:iki:ledger:close item=2 reason=done evidence=https://github.com/acme/lib/actions/runs/77`.
A close without evidence does not count. If a new child gets that label later, it joins the
set and holds #1 again until its own standing close has evidence. A reopened party no
longer counts. A child in another ledger is read through its mirror here, which carries
its close reason and evidence IRIs (and nothing else of it) from 0.27.9.

**Wait for a job to run on a new release.** On the follow-up check, #1, declare the
condition below with `when=ready`. There is no date in a condition. If readiness
turned on the clock, a cached answer could go stale without a write to invalidate it.
Have the job acknowledge from its verified principal after it runs. The worked test is
`scheduled_job_holds_next_until_its_principal_acknowledges`.

```turtle
@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .

[] a ledger:Condition ;
   ledger:requires [
       rdfs:label "release job has run" ;
       ledger:partyPrincipal <urn:iki:host:gonk:client:release-job> ;
       ledger:evidenceKind kind:github-actions-run
   ] .
```

```sh
# Run under the release-job principal with comment:default.
sink urn:iki:ledger:acknowledgment item=1 when=ready requirement=1 evidence=https://github.com/acme/lib/actions/runs/77
source urn:iki:ledger:next
# #1 can now be offered.
```

If the job has its own item, it can instead close `done` with evidence, as in the pin-move
example. An acknowledgment may name a requirement IRI rather than a number. With both
conditions present, an unqualified number selects the close condition, so use `when=ready`
or the ready requirement's IRI. The acknowledgment's maker can withdraw it using
`withdraw=<acknowledgment IRI>`, which holds the item again if nothing else meets the
requirement.

**Upgrade every host serving `next` or accepting claims for the ledger before declaring its first ready
condition.** A host without ready-condition support ignores `ledger:readyWhen` and can offer or claim the item.
The declaring write repeats that warning. Existing stores need no migration.

## Ledgers: a name, not a tag and not an argument

A label is *data*; a capability binds to a *resource name*. There is nothing for
`urn:cap:…` to attach to in "items labeled acme", so enforcement would have to live
inside the endpoint — declared-but-not-enforced, which this ecosystem refuses everywhere
else. A tag partition is a **view**; only a name can be a **boundary**. A `ledger=`
*argument* has the same defect: an argument is a value, the manifold still offers one
action, and a capability still cannot distinguish one ledger from another.

So a ledger is a segment of the IRI, and underneath it is a named graph:

| thing | IRI |
| --- | --- |
| the ledger's resources | `urn:iki:ledger:{name}:*` |
| its graph | `urn:iki:ledger:graph:{name}` |
| its graveyard | `urn:iki:ledger:graph:{name}:deleted` |
| its counter | `urn:iki:ledger:{name}:counter` |
| its items | `urn:iki:ledger:{name}:item:{id}` |
| its grants | `urn:cap:ledger:{read,write,delete,purge}:{name}` |

One store, one write lock, one process, many ledgers. There is **no create and no
destroy**: a ledger exists once something is filed in it, and the capability is what makes
one real. `urn:iki:ledger:ledgers` lists the ones a caller may read — a grammar does not
enumerate, so without that resource a partition would be a secret rather than a boundary.

**The short form is an alias, not a second door.** `urn:iki:ledger:append` and
`urn:iki:ledger:default:append` are the *same grammar match*: one binding, one row in the
catalog, one capability (`urn:cap:ledger:write:default`). A short form implemented as a
separate binding would carry a separate capability, and a short form that quietly widens
authority is the hole named ledgers exist to close. The canonical form is the long one —
an item filed through the sugar is still minted at `urn:iki:ledger:default:item:{id}`,
because the data has to say which ledger it is in even when the request did not.

⚠ **The sugar costs a reserved-word list.** `urn:iki:ledger:items` has to mean *the
default ledger's listing* rather than *a ledger called `items`*, and only one of those can
be true — so `append`, `items`, `next`, `policy`, `ledgers`, `lifecycle` and twenty others are not
available as ledger names, and a name that is refused says which word it must not use.
Names are otherwise lowercase letters, digits, `-` and `_`; the shape is fixed because the
name becomes a capability token that is matched **exactly**, and a token must not be
forgeable by spelling.

**A `blocks` edge cannot cross a ledger.** A link is not a reference: it changes the other
ledger's ready set, so a caller granted one ledger could make work in another
unschedulable, and the blocked ledger's `next` would have to either name an item its
reader cannot see or say "something blocks you" — one bit leaked, and no help to anybody.
`ledger:about` is the edge that crosses, because it names a resource rather than asserting
a membership, and nothing computes readiness from it.

**Ordering policies are global**, not per ledger: `urn:iki:ledger:policy:{name}` describes
code the host registered at boot, which is the same for every ledger it serves. Per-ledger
policy would be configuration living in data with no capability story, and a host that
really wants different orderings for different partitions already has the seam — `next`
takes `policy=`.

## Identity: the IRI is the name, `#12` is a label on it

An item is `urn:iki:ledger:{ledger}:item:{id}`, where `{id}` is 10 characters of Crockford
base32 over the millisecond clock — so ids sort in filing order — plus 13 more that make it
unique by construction: a sequence for each ledger that every mint in that ledger
increments, offset by a random nonce the process draws for that ledger on its first mint
there. The clock half makes a raw IRI listing readable; the sequence means two ids minted
by one ledger of one process can never collide, and the nonce keeps two counters (two
ledgers of one process or of two processes merged later, a restart under a fixed clock)
apart with 64 bits of chance. Comments are minted the same way.

**What an id reveals.** The millisecond it was minted, to anyone who reads it. And, to
anyone who sees two ids of the same ledger, how many ids that ledger minted between them on
one process (items, comments and events alike). It says nothing of any other ledger: until
ledger #5399 one counter served every ledger of the process, so on a host two teams share
the gap between two of your ids counted the other team's writes too. An id reveals no
content and grants nothing — every read and write is checked against a capability, and a
caller without the capability gets the same refusal for a guessed, a deleted and a real id.

The nonce comes from the operating system through `std`
natively and under WASI, and from `getrandom` over the JS `crypto` object in the browser
(`wasm32-unknown-unknown`), where `std` has no entropy source: before 0.6.1 every browser
load of the same module drew the same nonce, so two loads filing under one clock reading
minted the same IRI.

⚠ **Until 0.2.1 the second half was 6 characters of SHA-256 over the title and author**, on
the premise that one writer meant one write per millisecond. It does not: eight concurrent
filings of the same title minted one IRI between them (one item, eight numbers), and the
same note left on two items was one comment node that died with whichever item was deleted
first. Ids minted before 0.3 keep their 16-character shape and stay valid — an id is only
ever compared whole, never parsed.

`ledger:number` — `#12` — is the human handle, and every endpoint accepts either form,
because a person types `12` and a machine carries the IRI. It is allocated from the
ledger's own `urn:iki:ledger:{ledger}:counter` **inside the same SPARQL UPDATE that writes
the item**, so two concurrent appends in one process cannot take the same number (the
store's one-writer rule excludes other *processes*, not other *requests* — a
read-modify-write across two round trips would have raced). The counter is a resource in
the graph rather than process state, which is why a **restart continues the numbering** and
why a delete or a purge can never make a number be reused: two pieces of work sharing a
name would invalidate every reference anybody wrote down.

**Numbers are per ledger**, so the display form carries the name once there is more than
one: `acme#12`, and a bare `#12` in the default ledger. Sharing a counter would have made
`#12` ambiguous, and would have leaked one ledger's activity to another through the gaps
in its sequence. A number qualified with a *different* ledger's name is refused rather
than looked up: `acme#12` and `#12` are different items, and silently resolving the wrong
one is the worst available answer.

## Guard an item write

Read the item's JSON `item.digest` or Turtle `ledger:digest`. Send that whole value as
`if_digest=` with an item edit, close, reopen or item Delete. The store checks it inside
the write. Without it, an edit can replace a change made since your read.

The digest covers title, body, priority, filed-against revision, status and close verdict.
Comments, claims and labels leave it unchanged. A claim holder can also send `epoch=` on
edit or close. If the digest differs, read the item again and reconcile your changes before
retrying. With `as=application/json` the Conflict payload is JSON with `message`, `expected`
and `held`. A null digest means a covered field has multiple values that need repair.

**Check the action's Meta for `if_digest` first and upgrade every host serving this ledger
before relying on the guard.** Older hosts silently ignore the argument. No migration is
needed. These four actions now refuse arguments outside their declared inputs and the
transport names `content-type`, `received`, `client` and `principal`. Item Delete also
accepts the empty inline `content` argument the command line sends when no text follows
the target. Even a single space is refused.

### Close only if nobody has claimed it since you looked

`digest` does not cover claims, so a close guarded by it alone still releases a claim made
after your read. Read the item's JSON `item.claim_digest` or Turtle `ledger:claimDigest` and
send it as `if_claim_digest=` on close. The close's update checks it in its first operation,
beside `if_digest`, so a claim or hand-back that lands between your read and the write, or
the release of a claim you saw, leaves nothing written. It works alone, with `if_digest` and with `epoch=`. To close
an item you know is claimed, send the claim digest you saw. A close without it behaves as
before.

The claim digest covers holder, principal, claim epoch and what the item awaits, never the
lease's end, so a renewal by the same holder leaves it unchanged. It is framed as `digest`
is: SHA-256 over `ledger-claim-digest/1`, then for each of holder, principal, epoch and
awaiting the value's length in characters, `:`, and the value, an absent field being empty.
The epoch counts only while somebody holds the item: a release keeps the epoch in the store
while the JSON shows `claim: null`, so an unclaimed item has one claim digest whatever its
past. A close sent with the digest of an unclaimed item is therefore accepted when somebody
claimed and released it in between: nobody holds it, so nothing is lost. A new claim after a
release still moves it, because a held claim carries its epoch.
From the JSON face those are `claim.holder`, `claim.principal`, `claim.epoch` in decimal, and
`awaiting` as its IRI (`urn:iki:ledger:awaiting:dispatcher` or `…:person`). The JSON
Conflict payload adds `expected_claim` and `held_claim`. Older hosts refuse the argument by
name, so look for `if_claim_digest` in the close action's Meta before sending it.

## Keys: file once, under your own name

`append key=<k>` files an item under **the caller's own name for it** — a hook's finding id,
an importer's issue id — and that name is unique in the ledger. If an item already carries
the key, **nothing is filed** and the answer names that item, marked:

```text
$ sink urn:iki:ledger:append key=urn:kata:issue:01JZ <<< "Port the importer"
#7 urn:iki:ledger:default:item:01m4a2…
$ sink urn:iki:ledger:append key=urn:kata:issue:01JZ <<< "Port the importer"
#7 urn:iki:ledger:default:item:01m4a2… existing open
$ sink urn:iki:ledger:append key=urn:kata:issue:01JZ <<< "Port the importer (re-run)"
#7 urn:iki:ledger:default:item:01m4a2… existing open differs
```

A filing answers exactly as before, `#N <iri>`; `existing` is a third word a filing never
has, followed by the item's status (`open`, `closed` or `deleted`). In the JSON face it is
`"outcome": "existing"`.

**`differs`** (ledger #4058). A keyed append stores a fingerprint of what it filed beside the
key (`ledger:keyFingerprint`: a `sha256:` digest of the title, the body and the set of labels
it set, as stored). A later append under the same key compares its own: on a match the
answer is `existing <status>` as above, and on a mismatch a fourth word says so,
`existing <status> differs`, `"differs": true` in JSON (missing otherwise). Nothing is filed
either way, and a mismatch is not refused, because a re-sync that edits a title upstream is
legitimate; the flag is what lets a fan-out reusing fixed keys across waves see that it
landed on last wave's closed item. Label order and repeats are not a difference. The
fingerprint records the filing, not the item's content today, so an edit made in the ledger
does not make a faithful replay differ. A delete and a purge keep it on the tombstone with
the key. A key filed before ledger #4058 has no fingerprint and is not compared: it answers
`existing <status>` whatever the content.

★ **The check and the filing are one store update.** The append's SPARQL carries
`FILTER NOT EXISTS { ?taken ledger:key "<k>" }` beside the counter's allocation, so when the
key is taken the update matches nothing and writes nothing — no item, no number spent — and
the store holds its write lock across one update's evaluation and insert, so two appends
cannot both see the key free. That is the whole point: the pattern it replaces (list the
items `about` the key, append when the list is empty) is a check-then-act race, and two
hooks running at once both filed. `tests/keyed_append.rs` reproduces that race and pins the
fix — eight concurrent keyed appends, twenty rounds, one item each time — and
`tests/durable.rs` runs the same on RocksDB.

**A deleted item's key stays taken.** The tombstone a delete leaves carries the key (and
keeps it through a purge, as it keeps the number: a key is a name, not content), so a keyed
append replayed after a delete answers `existing deleted` rather than filing the item
again. A keyed append is exactly the request that gets replayed — a hook re-run, an import
run twice — and a replay must not resurrect what someone deliberately deleted. Filing it
again is a deliberate act: another key, or none.

**A replay does not write, so it does not invalidate.** Because a taken key stays taken, the
append looks the key up first and answers `existing` without sending the store an update at
all. That matters more than the round trip it saves: the kernel cuts
`urn:iki:store:graph-update` after every successful write *whether or not it changed
anything*, so a no-op update still invalidated every cached `next`, `items` and item read,
and a re-sync that sends one keyed append per task it knows about was a cache flush. A key
read as free proves nothing, so a free key still goes through the guarded update above. The
one remaining no-op write is the race the guard exists for: two appends that both read the
key as free, where the second one's update finds it taken and still cuts.
`tests/noop_keyed_append.rs` pins both halves — a replay leaves cached reads cached, a
filing still invalidates them.

A key is ASCII letters, digits, `-`, `.`, `_`, `~` and `:`, at most 256 characters, compared
exactly. The shape is fixed so a key is a legal IRI segment **and survives gonk's HTTP
door**, which maps an IRI to a URL path by turning every `:` into a `/` — so a `/` in a key
would come back as a different key. Both foreign ids the gonk bridges carry fit as they
stand. It is unique **per ledger**: two ledgers may use one key.

★ **An IRI that does not fit is keyed by its digest, and that is the contract** (ledger
#1315). The shape is the same for a comment key, so an arbitrary IRI minted elsewhere (a
taker's report IRI, say) may not be spellable as one: `/`, `?`, `#` and `%` are refused, and so
is anything past 256 characters. The answer is NOT a wider alphabet, for three reasons:
no alphabet removes the need, since an IRI has no length bound and a key must; `#` and
whitespace cannot cross the engine grammar as a `key=` value at all; and widening is additive
while narrowing would strand keys already filed, so the narrow set is the reversible choice. A
caller with such an IRI keys it as `{its own prefix}sha256:{64 lowercase hex of the IRI's UTF-8
bytes}`, which fits with up to 185 characters of prefix, and keeps the IRI itself in the comment
text. `parse_key` refuses with that advice, and a test pins that the digest
form is a legal comment key and that the IRIs it stands for are not (`tests/worker_grant.rs`).

Finding an item by its key:

| form | where |
| --- | --- |
| `urn:iki:ledger:{ledger}:item:key:{key}` | the item resource itself — Source, Exists, Sink, Delete |
| `item=key:{key}` | every write that names an item (`comment`, `close`, `link`, `claim`, …) and `purge` |
| `items key={key}` | a filter, composing with the others — `status=all` to include a closed item |

### Keyed comments: comment once, however often the request arrives

`comment key=<k>` is the same idea for a comment (since 0.7.0, ledger #1178): if a comment in
the ledger already carries the key, **nothing is written** and the answer names that comment,
marked `existing`. A hand-back relayed by a mirror, or a hook that reports and then re-runs,
is exactly the request that arrives twice:

```text
$ sink urn:iki:ledger:comment item=12 key=urn:collab:bobby:msg:01m4… <<< "Handed back: PR 41 merged"
commented on #12 (urn:iki:ledger:default:comment:01m4…)
$ sink urn:iki:ledger:comment item=12 key=urn:collab:bobby:msg:01m4… <<< "Handed back: PR 41 merged"
commented on #12 (urn:iki:ledger:default:comment:01m4…) existing
```

- **The check is a clause of the write**, as for the append: both halves of the comment's
  update carry `FILTER NOT EXISTS` over the key, so of concurrent keyed comments exactly one
  writes (`tests/worker_grant.rs`). A taken key is answered with no write at all, so a replay
  invalidates nothing.
- **The item in the answer is the one the existing comment is ON**, which a replay naming a
  different item would otherwise hide. In JSON: `"outcome": "existing"`, `key`, and `comment`
  as it was written (the replay's own text is not stored).
- **A comment key is a different name from an item key** (`ledger:commentKey`, not
  `ledger:key`): one string may name an item and a comment, and neither blocks the other.
- ⚠ **Unlike an item's key, a comment's leaves with its item.** Deleting an item moves its
  comments, keys and all, to the graveyard; a replay naming the deleted item is refused as not
  found, but one naming a different live item would write. Comments have no tombstones.

### Decision comments

`urn:iki:ledger:{ledger}:decision` takes `item=`, `decided-by=`, `decided-at=`, and the
decision text as `content`. Use an absolute actor IRI, which can name a collective, and
an `xsd:dateTime` with a timezone, such as `2026-11-01T18:30:00Z`. The ledger refuses
date-only values and times later than its clock.

The write records both `ledger:Comment` and `ledger:Decision` types and uses the comment
grant and the ledger's graph grants. The filer asserts the decision maker and time.
Standard author, committer, and creation fields record the filing separately. Decisions
follow ordinary comment rules for configured write shapes, hand-back clearing by a
dispatcher, shared comment keys, and optional claim epoch fences. Recording a decision
leaves the item's open or closed status as it was.

Item detail shows labeled decision maker and decision time lines with `(claimed)`.
JSON includes `kind: "decision"` and, for each present fact, `decided_by` or `decided_at`
with a matching `_status` of `"claimed"`. Turtle uses `ledger:decidedBy` and
`ledger:decidedAt`, whose vocabulary definitions identify them as assertions by the filer.
Readers omit missing, malformed, or ambiguous decision facts. Existing comments retain
their fields and need no migration.

### Resending writes after a lost answer

On `append`, `key=` is the permanent name of an item. A later append with that name files
nothing and answers `existing` in plain text or `"outcome": "existing"` in JSON.
`item=key:…` only selects an item and does not make another write safe to resend.

**Request tokens** (ledger #4059 and #4057). `append`, `comment`, `note`, `decision`, `close`,
`reopen`, `defer` (both verbs) and a claim's release take `idempotency-key=`. Their contracts
declare `resend_safe_with_key("idempotency-key")` with the window as `ik:resendWindow`. A token is
one attempt at one write: ASCII letters, digits, `-` `.` `_` `~` `:`, at most 256 characters.
A repeat under it, from the same principal, within the window, answers the first answer byte
for byte and writes nothing. A retried append files only once, and a retried close, reopen,
deferral or release no longer posts its `content=` note twice. The rules:

- The token is scoped per endpoint resource, principal and token. `comment`, `note` and
  `decision` share one scope, as they share `key=`'s namespace.
- A repeat with any other argument changed is refused: `InvalidArgument` on
  `idempotency-key`, "was used for a different request".
- A success is recorded, and so is a Conflict, NotFound or Gone the endpoint produced. A
  Denied, an InvalidArgument and a transient failure are not, so their retry runs again.
- A repeat while the first attempt still runs in this process is answered `RetryAfter`.
- The window is 24 hours unless the host sets `SpaceConfig::resend_window`, and never less.
  After it, the token is a new request.
- A filing or comment and its `ledger:Replay` land in the same store update. A comment's
  record belongs to its item, so a delete archives it and a purge destroys it. An append
  receipt contains the item identity and status but not its title or body. It stays in the
  ledger graph through deletion or purge so a retry of a lost filing within the window does
  not recreate it.

**Schedule expiry in the host.** Like the lease lapse sweep, the ledger exposes a Sink and
starts no timer. Schedule `sink urn:iki:ledger:{ledger}:sweep-replays` per ledger (or
`sink urn:iki:ledger:sweep-replays` for the default ledger) under `write:{ledger}` with
store read and write grants for both the ledger graph and its graveyard. Use the same
resend-window configuration as the writers. Each tick considers up to 128 receipt subjects
per graph and removes each batch in one guarded store update. It rechecks expiry in that
update so a live replacement is not removed. If a token was archived more than once under
the same subject, the sweep waits until all of its timestamps have expired.

A receipt stops answering at the end of its resend window, whether or not the sweep has
run. Expired receipts can remain until a scheduled tick reaches them, so set a cadence
that can keep up with new receipts. The sweep does not delete items, comments, tombstones,
or permanent `key=` mappings. Existing stores need no migration.

On append and comment, a caller may send both `key=` and `idempotency-key=`. Only the token
declares a safe resend to clients. If the natural key was already taken on the first attempt,
the token remembers that first `existing` answer, even if the item's status changes.

The history import Sink declares `resend_safe()`: every accepted event already has a
caller-supplied source ID in its Turtle content. Replaying a batch records no new events;
JSON answers `existing`, and plain text says how many were already recorded.

Claims remain undeclared. Repeating a same-holder claim preserves its epoch and records
no second claim event, but renews its lease from the new request time. It can also take a
new claim after a release. A lost answer is therefore not permission to resend a claim.

A state move (`item:{id}:state`) takes `idempotency-key=` too (ledger #4061): that token is
the durable, caller-supplied move identity the compare-and-set lacked. Without one, a resend
after a successful move still answers Conflict: `from=` is a state precondition, not a request
ID, and after a cycle back to that state an identical request can move again, so `from` is
never a resend key. Under a token, a retry from the same principal answers the first
transition byte for byte (`#1 queued (was filed)`) and writes nothing. A different caller, or
the same caller under another token, still meets the Conflict, so "already there" never hides
a real racer. The record is in the compare-and-set's own update: the move and its record land
together or not at all. A move's `content=` note is written after the move, so if that write
fails, a retry answers the move and does not post the note.

### Handing back: an item awaiting its dispatcher

A worker that finishes hands the item back with its evidence, and from then on the item waits
for whoever dispatched it to check the evidence and close it. `comment handback=true` (since
0.8.0, ledger #1199) makes that a STATE of the item rather than a convention in a comment's
text:

```text
$ sink urn:iki:ledger:comment item=12 handback=true <<< "https://github.com/x/y/pull/41 — CI green"
commented on #12 (urn:iki:ledger:default:comment:01m4…) awaiting-dispatcher
$ source urn:iki:ledger:next
…
  not #12: handed back, awaiting the dispatcher
$ sink urn:iki:ledger:comment item=12 rejects=true <<< "CI is red on main; see the run"
commented on #12 (urn:iki:ledger:default:comment:01m4…) cleared-awaiting
```

- **Under the comment grant, in the same update as the comment.** A worker cannot label (that
  needs `write:{ledger}`), so the hand-back rides on the one write it has: the comment and
  `ledger:awaiting <urn:iki:ledger:awaiting:dispatcher>` land together or not at all. A keyed
  hand-back replayed writes neither, so a replay cannot re-set a state the dispatcher has since
  cleared.
- **`next` does not offer it**: `why: "awaiting-dispatcher"` in JSON, `handed back, awaiting the
  dispatcher` in text. Before this, the worker released the item and `next` offered it to the
  next worker as if nothing had happened (`tests/awaiting.rs` is the reproduction).
- **The hand-back is the reason even while the worker still holds the claim** (0.12.0, ledger
  #1455). A worker that hands back without releasing was reported as `claimed by worker-1`
  through 0.11.1, which is true and is not what anyone should act on; the hand-back is what the
  dispatcher acts on, and it outlasts the release, so `next` gives it first and the reason does
  not change when the worker lets go.
- **What clears it**: close (closed work awaits nobody), reopen, a comment with `rejects=true`
  (the evidence did not hold; the item is ready again), and **any comment from a caller holding
  the close grant** (`close:{ledger}` or `write:{ledger}`, which root holds): the dispatcher
  speaking on a handed-back item is the answer to it. A worker's ordinary comment leaves it
  standing; a worker clears it only by saying `rejects=true`. `handback=true` and
  `rejects=true` together are refused.
- **Only on open work** (since 0.11.1, ledger #1418): `handback=true` on a closed item is
  refused with a `Conflict` naming the item and its state, and writes nothing. Until 0.11.1 it
  wrote `awaiting` on the closed item. The comment and its `awaiting` carry the same condition
  in the store update, so a hand-back racing a close writes neither. An ordinary comment on a
  closed item is still written.
- **A reject says which hand-back it rejected** (ledger #3071). A comment that clears `awaiting`
  (`rejects=true`, or any comment from a caller holding the close grant) writes
  `ledger:rejects` to **every** hand-back on the item nothing has rejected yet, in the update
  that clears it, so a hand-back posted on top of a worker's cannot shield the worker's. It
  shows as `"rejects": ["<comment iri>", …]` on that comment's JSON (missing on any other), a
  `rejects: <comment iri>` line under its header in text, and the triple in Turtle. Who rejected
  is that comment's own attribution: under the comment grant anyone may say `rejects=true`, so a
  reader deciding what to trust reads it. A hand-back is found by `ledger:handBack`, written
  with it since this change, or by `ledger:handedBackBy`, so one written earlier with a holder is
  found too; an earlier one nobody held cannot be named, and one rejected before this change says
  nothing until a later reject on the item names it. A close or a reopen writes no `rejects`: neither says the evidence did not hold.
- **On every face**: `awaiting: dispatcher` in the item's text (and `awaiting-dispatcher` at the
  end of its line in a listing), `"awaiting": "dispatcher"` in JSON (`null` otherwise), the
  triple in Turtle, and `"handback": "set"` or `"cleared"` on the comment's JSON answer. The
  doctor does not call a handed-back in-flight item `abandoned`, and reports a closed item
  still awaiting (`awaiting-closed`), which only a write around the ledger leaves.
- ⚠ **A claim is untouched by either**: the worker releases its claim as before. An item
  awaiting its dispatcher can still be claimed (the dispatcher may, to review it); `next` simply
  does not offer it.

### Asking a person: a question that keeps the claim

Since 0.28.2 (ledger #5261, step 1 of [`docs/design/question.md`](docs/design/question.md)) the
holder of a claim can ask a person a question and keep its claim:

```text
sink urn:iki:ledger:acme:comment item=12 epoch=1 asks=true content="Keep the old column for one release?"
asked a question on acme#12 (urn:iki:ledger:acme:comment:01m4…) awaiting-person
```

- **One update.** The comment is marked `ledger:question` with `ledger:questionEpoch` and
  `ledger:questionHolder`, read from the claim, and the item gets `ledger:awaiting
  <urn:iki:ledger:awaiting:person>`. The claim, its epoch and its lease are left as they are.
- **Only the holder, at the current epoch, on a working claim.** A caller that does not act as
  the claim's principal is refused (`Denied`); an old epoch, a closed item and a handed-back item
  are refused (`Conflict`), and nothing is written.
- **At most 2 questions per claim epoch**, counted inside the update, so two racing asks cannot
  both pass. `SpaceConfig::questions_per_epoch` changes the number; 0 turns asking off.
- **On every face**: `awaiting: person` in the item's text (`awaiting-person` at the end of its
  line), `"awaiting": "person"` in JSON; the question's stamp is followed by `question from
  worker-1 at epoch 1, waiting for an answer` (or `withdrawn, no longer waiting for an answer`),
  and in JSON it has `"kind": "question"`, `"epoch"`, `"holder"` and `"state"` (`waiting`,
  `answered`, `withdrawn` or `ended`). `ended` is a wait that stopped with no answer and nothing
  on the ledger to say why, which is what a host at 0.28.1 or older leaves when a dispatcher's
  comment clears it (ledger #5263).
- **What ends it.** An answer (below), a hand-back, a release, a takeover, a close and a reopen.
  A comment, even a dispatcher's, leaves it waiting, and its answer says so (`; the question is
  still waiting …` in text, `"question"` in JSON); it still clears a hand-back.
- **Listed, never called stalled** (since 0.28.2, ledger #5263). `items awaiting=person` lists the
  items whose holder asked, and `items awaiting=dispatcher` the ones handed back; any other value
  is refused. `next` leaves a question's item out as `waiting on a person to answer a question
  from worker-1` (`why: "awaiting-person"`, with `holder`). While the question waits, the item is
  in neither `stalled` nor the doctor's `lease-expired`, whatever its lease says; the doctor's
  `question-stale` reports a question that has waited longer than `question-age`.
- **One claim period to resume after the answer** (since 0.28.3, ledger #5301). Once the answer
  to the last waiting question clears the wait, the holder has the claim's own lease length
  (`ledger:lease`), counted from that answer's time, to resume. Until then the item is not
  stalled: `next` leaves it out as `claimed` with its holder, and it is in neither `stalled`
  nor the doctor's `lease-expired`, and `lapse` records nothing for it. After that it is stalled
  as any claim is. The claim runs out at the later of that and `ledger:leaseExpires`, so a
  lease that ends later is not shortened. Only an answer to a question asked at the claim's
  current epoch counts, the latest of them if several: an ordinary comment does not extend it,
  a takeover's new claim gets no grace from the old answer, and a withdrawn question, or one
  whose wait ended with no answer, gives none. A claim with no lease never runs out, as before.
  Nothing is stored: no lease is written or extended, the item's JSON still shows the lease's
  own end, and renewing, taking over, releasing and claiming accept and refuse what they did. A
  cached `next`, `stalled` or doctor answer expires when the grace ends.

### Answering a question

Since 0.28.2 (ledger #5262, step 2 of the design) a person answers with a dispatch note that
names the question:

```text
sink urn:iki:ledger:acme:note item=12 epoch=1 answers=urn:iki:ledger:acme:comment:01m4… content="Keep it for one release."
note to worker-1 at epoch 1, sent under the dispatcher grant on acme#12 (urn:iki:ledger:acme:comment:01m5…), answering the question urn:iki:ledger:acme:comment:01m4…
```

- **Who.** Anyone with `close:{ledger}` or `write:{ledger}` and a principal, as for any note.
- **One update.** The note is written to the holder at its epoch with `ledger:answers
  <question>`, its `answered` entry is added to the transition feed, and, once no other question
  on the item waits, `ledger:awaiting` is cleared. Two questions share the one wait: answering
  one leaves the item awaiting a person, and the answer to the last one still waiting clears it.
  A withdrawn question counts as settled. The holder reads every answer in `item:{id}:notes`.
- **The first answer wins.** The update holds only while the question waits and no note answers
  it, so of two answers racing to one question exactly one is written. A second answer is a
  `Conflict` naming who answered and when, and saying to send a note without `answers=` to add
  to it. A withdrawn or ended question is a `Conflict`; a comment that is not a question, or another
  item's question, is refused (`InvalidArgument`). Nothing is written when refused.
- **On every face.** The question's line becomes `question from worker-1 at epoch 1, answered by
  <principal> at <time> under the dispatcher grant` (or `the write grant`); the note has the line
  `answers question: <iri>` under its stamp. In JSON the question has `"state": "answered"` and
  `"answer": {"note", "by", "at", "grant"}`, and the note has `"answers"`; in Turtle the note
  carries `ledger:answers`.
- **The feed.** A question writes an `asked` entry and an answer an `answered` entry, each in
  the same update as its change. A question asked on a host at step 1 has no `asked` entry; it
  can still be answered, which writes only its `answered` entry. Nothing is back-filled.
- ⚠ **Upgrade every host that serves the ledger first.** A host at 0.28.1 or older shows the raw
  IRI, reports the item in `next` as handed back, clears the question on any dispatcher comment,
  and leaves `awaiting person` behind on a release or takeover (this version clears that leftover
  on the next first claim or comment).

## Dispatch notes: the dispatcher speaking to the holder, on the record

A worker treats every comment as data, because anyone holding the comment grant can comment. A
**dispatch note** (ledger #3718, designed in [`docs/dispatch-notes.md`](docs/dispatch-notes.md))
is how the dispatcher corrects a running worker through the ledger instead:

```text
sink urn:iki:ledger:acme:note item=12 epoch=2 content="Stop and rebase on main first"
note to worker-1 at epoch 2, sent under the dispatcher grant on acme#12 (urn:iki:ledger:acme:comment:…)
```

- **A comment kind with its own resource.** A note is a `ledger:Comment` that is also a
  `ledger:DispatchNote`, so every reader that lists comments shows it. It is written through
  `note`, not a flag on `comment`, so the comment grant's door is unchanged.
- **The dispatcher's grant, and a principal.** `note` needs `close:{ledger}` or
  `write:{ledger}`, the grants this ledger already treats as the dispatcher's; there is no grant
  of its own. A capability with no principal, root's included, is refused (`Denied`).
- **Addressed to the current claim, checked inside the write.** `epoch=` is required, and the
  note lands only while the item is claimed at exactly that epoch, by the same clause in the
  store update that fences a holder's writes. The recipient (`ledger:noteHolder`,
  `ledger:noteTo`) is read from that claim in the same update, never from an argument. A note
  to an epoch that is not current is refused and nothing is written:
  `Conflict: acme#12 is held by worker-2 at epoch 3, not epoch 2, so the note was not sent`.
- **Recorded facts.** `ledger:noteEpoch` and `ledger:noteGrant` (the grant IRI that admitted
  it) beside the committer, the verified principal. In JSON a comment has `"kind": "note"`,
  `"kind": "decision"`, `"kind": "question"` (since 0.28.2, see "Asking a person") or
  `"kind": "comment"`, and a note also has `"to": {"holder", "principal"}`, `"epoch"` and
  `"grant"`; in text a note's stamp is followed by `note to worker-1 at epoch 2, sent under the
  dispatcher grant`.
- **Resend once.** `idempotency-key=` works as on `comment`: a dispatcher resending after a
  dropped connection gets the first answer, and the note is recorded once. `key=` works as
  `comment key=`: the note already recorded, marked `existing`.
- **The worker's side.** `source …:item:12:notes` answers the notes to the caller's current
  claim, oldest first (`after=<note iri>` for only later ones), in text, JSON and Turtle; a
  capability that does not act as the claim's principal is refused. `claim renew=true` ends
  `, 1 unread note` while a note to the claim is unacknowledged, and
  `comment item=12 epoch=2 acks=<note iri>` records `ledger:acks` on the worker's comment
  (`acknowledges note: …` in text, `"acks"` in JSON), which clears the count. An
  acknowledgment is the holder's: like the notes read, `acks=` from a capability that does not
  act as the claim's principal (the dispatcher acknowledging its own note, or another worker
  that knows the epoch) is refused (`Denied`) and nothing is written, checked again inside the
  write's update so a claim that changes hands in between is not acknowledged by its caller.
- ⚠ **What a note never does**, each pinned in `tests/dispatch_note_gap.rs`: widen a grant (it
  carries no capability, and no argument on `note` changes a claim, a lease, a label, a state
  or a grant), act on the item (it never claims, releases, renews, closes, reopens or hands
  back, and it does not clear a hand-back; the one exception is that a note with
  `answers=<question>` ends the item's wait on a person once no other question waits), reach a later epoch (even the same worker's next
  claim), or be edited (comments are append-only). `note` is a reserved ledger name.

## Checkpoints: where the work stands, written by the holder

A checkpoint (ledger #5456, [the design](docs/design/checkpoints.md)) is a short, bounded record
the agent holding an item leaves, so the next agent continues from facts instead of prose:

```text
iki sink urn:iki:ledger:acme:checkpoint item=1 epoch=3 \
  content='{"by":"agent","status":"3 of 5 tests pass","next":"Fix the total line","work":"none"}'
iki source urn:iki:ledger:acme:item:1:checkpoint
```

- Only the claim's holder writes one, at its current epoch and as the claim's principal; a
  stale epoch is a Conflict and writes nothing. At most 10 a claim at one epoch.
- `content` is one JSON object of at most 8 KiB with a closed shape: `by`, `status`, `next`
  and `work` are required; `branch`, `commit`, `done`, `findings`, `chose`, `blockers`, `open`
  and `artifacts` are optional. A value that looks like a well-known secret is refused.
- The arguments are `item`, `epoch`, `content`, `key` and `as`; any other is refused. A `key`
  already in use answers the existing checkpoint only when it is the same checkpoint on the
  same item, and is a Conflict otherwise.
- The ledger writes beside it the holder, the epoch, the lease end, and the checkpoint it
  supersedes. A checkpoint never hands back, rejects or asks, and never changes `awaiting`.
- Its text is another agent's data: it is escaped on the plain faces and grants nothing.
- A checkpoint is a `ledger:Comment`, but a comment write shape (`WriteKind::Comment`) does
  not apply to it: it is checked against `ledger:CheckpointShape` instead.
- `checkpoint` is a reserved ledger name.

## Agent sessions: a summary on the hand-back

Since 0.22.0 (ledger #3022) a worker records the RAW, content-free facts of its agent run on the
hand-back it just made, at `urn:iki:ledger:{ledger}:item:{id}:sessions`, under
`urn:cap:ledger:session:{ledger}` (in the worker grant; `write:{ledger}` covers it too):

```text
$ sink urn:iki:ledger:acme:comment item=12 handback=true <<< "PR is up, CI green"
$ sink urn:iki:ledger:acme:item:12:sessions <<< '{"session": "0b5e41aa", "machineName": "lawnboy",
    "harness": "claude", "model": "claude-opus-5-5", "exitStatus": 0, "wallClockMs": 1830000,
    "turns": 41, "toolCalls": 118, "inputTokens": 5120, "cachedInputTokens": 880000,
    "cacheCreationTokens": 64000, "outputTokens": 21000}'
recorded session 0b5e41aa on acme#12's hand-back
```

- **Content-free, and the shape says so.** Each key is the `ledger:` property of that name, and
  the node is checked against `ledger:SessionSummaryShape` in `src/vocabulary.ttl`, a CLOSED
  SHACL shape. A key it does not name (`transcript`, `prompt`, `cost`) is refused as
  `InvalidArgument` and nothing is written, as is a harness other than `claude` or `codex`, a
  negative count or a missing required field. There is no cost field.
- **A separate request after the hand-back**, so a refused summary leaves the hand-back
  standing. It is recorded on the item's newest hand-back comment (`ledger:handBackEvent`); an
  item with none is a `Conflict`. The same session sent again on the same hand-back writes
  nothing; on another hand-back it is a `Conflict`, because one session hands back once.
- **Named singular, type first**: `urn:agent:session:id:{id}`, the harness's own session id. The
  older `urn:agents:session:{id}` an `about` edge may carry is linked by `owl:sameAs` and never
  rewritten. A worker still cannot write `about`; the dispatcher sets it at close.
- **The read face is one item's sessions**, newest first, in text, Turtle and JSON. Nothing
  here totals across items, holders or models, and nothing prices a run.
- **And the ledger's whole set** (ledger #3647): `urn:iki:ledger:{ledger}:sessions` is every
  summary in the ledger, newest first, paged with `limit` (default 50; `0` means 500) and
  `offset`, raw: the same fields, no totals and no cost. Each summary names its item by id only
  (`item: acme#1 urn:iki:ledger:acme:item:…` in text, `item` as `{number, display, iri}` in JSON),
  never by title. There is no total either: the text face ends `more sessions follow: read again
  with offset=50` when there are more, and JSON gives `next_offset` (`null` on the last page).
  It reads under `urn:cap:ledger:summaries:{ledger}`, a grant that admits this set and **no item
  text**: `item:{id}`, `items`, `next`, an item's history and an item's sessions are each
  `Denied` under it. The name is deliberately not `session:…`, so it falls outside the WRITE
  family `urn:cap:ledger:session:*`: a worker's session grant does not read the set, and this
  grant records nothing. `read:{ledger}` covers it too. ⚠ `sessions` is now a reserved ledger
  name. `tests/session_set.rs` runs under exactly the summaries grant and the store grant below.
- **In a graph of their own** (ledger #3661): `urn:iki:ledger:graph:{ledger}:session` holds a
  ledger's summaries and nothing else, so "reads nothing else" holds at the store too. The
  summaries grant pairs with that graph's store read grant,
  `urn:cap:store:read:graph:urn:iki:ledger:graph:{ledger}:session`, and NOT with the ledger
  graph's, which reads every title. Under exactly those two lines the set reads, the store's
  `urn:iki:store:graph-select` over the ledger graph is `Denied`, and no door, the ledger's or the
  store's, answers an item's title (`tests/session_set.rs`). A summary names its item by IRI and
  by number (`ledger:sessionItemNumber`, which the ledger writes), never by title, so the set
  needs no read of the ledger graph. Reading an item's sessions, recording one, deleting and
  purging each need the new graph's store grants as well; see "What is enforced, and where".
- **Moving what 0.22.0 recorded** is an explicit, one-time step, never run at startup.
  Summaries recorded before ledger #3661 are in the ledger graph, where the summaries grant no
  longer looks. Read the plan first; it writes nothing:

  ```text
  $ sink urn:iki:ledger:acme:sessions <<< plan
  acme: 2 session summaries (22 triples) would move from urn:iki:ledger:graph:acme to urn:iki:ledger:graph:acme:session. This is a plan: nothing was written
    session 0b5e41aa on acme#12, 11 triples
    session 4f2a9c01 on acme#7, 11 triples
  To move them, send `move` to this resource
  $ sink urn:iki:ledger:acme:sessions <<< move
  acme: moved 2 session summaries (22 triples) from urn:iki:ledger:graph:acme to urn:iki:ledger:graph:acme:session
  ```

  It takes `urn:cap:ledger:write:{ledger}` and the store read and write grants of both graphs.
  Each batch of 100 is written to the session graph first and removed from the ledger graph
  second, as exactly the triples read, adding each item's number, so an interrupted `move`
  leaves a summary in both graphs and running it again finishes; a second run says
  `no session summaries … to move; nothing written`. Summaries a delete already archived stay
  in the graveyard, which no summaries grant reads.

## Aliases: an external id, in a scheme one principal owns

Since 0.15.0 (ledger #2828) an item may carry many **aliases**, each a `(scheme, value)` pair
unique per scheme across the deployment: `kata:01m6c5bjbm…` and `kata:web#3f2` from an import,
`roborev:job/88`, `gh:acme/web#12` from a GitHub sync, or an item's handle from a ledger it was
moved out of. Every reference that takes an item resolves one: `item=gh:acme/web#12`,
`urn:iki:ledger:acme:item:kata:01m6c5bjbm…`, and the alias's own IRI. An item PART
(`…:item:{id}:state`) does not, for the reason it refuses a key: a value may hold a `:`.

**An alias is not a key.** The idempotency key (`append key=`) is unchanged, an item's primary
name stays `ledger#N`, and a new item carries no alias.

```text
$ sink urn:iki:alias:scheme:gh                                 # as the sync's principal
scheme gh owned by urn:iki:gonk:client:gh-sync
$ sink urn:iki:alias:scheme:gh:value:acme%2Fweb%2312 acme#12
gh:acme/web#12 names acme#12 urn:iki:ledger:acme:item:01m4a2…
$ source urn:iki:ledger:acme:item:gh:acme%2Fweb%2312           # or item=gh:acme/web#12
```

Every scheme and alias is in one deployment-wide graph, `urn:iki:alias:graph`, skolemized as
`urn:iki:alias:scheme:{scheme}` and `urn:iki:alias:scheme:{scheme}:value:{value}`, with the value
percent-encoded outside `A-Z a-z 0-9 - . _ ~`. The resources are a space of their own,
`ikigai_ledger::alias::space()`, bound beside `space()`.

★ **It is a new authority boundary, and these are its rules:**

| to | you need |
| --- | --- |
| register a scheme | `urn:cap:alias:scheme:{scheme}` and a principal; the principal becomes the owner. The first registration wins, inside the write; another principal is refused naming the owner |
| give an item an alias | to own the scheme (data, checked inside the write) **and** `urn:cap:ledger:alias:{ledger}` or `write:{ledger}` on the item's ledger. A non-owner is refused naming the owner; an alias already naming another item is refused naming that item |
| remove an alias | to own the scheme |
| read the aliases graph | `urn:cap:store:read:graph:urn:iki:alias:graph` (and `…:write:graph:…` to write it) |
| resolve an alias to an item | the aliases graph's read grant **and** read on the item's ledger |

⚠ **Reading the aliases graph reveals that items exist**: an alias names an item IRI, which
carries its ledger and opaque id (never its title or body). Issue that grant to an importer, a
sync or an operator, and to nobody you would not show the list of ledgers. Resolution never
names an item to a caller without read on its ledger: an alias of such an item answers word for
word what an alias nobody holds answers, and an alias of an item in another ledger the caller
can read is refused the way a foreign item IRI is. A reference that is not an alias reads
nothing new and needs no new grant.

Uniqueness and ownership are decided in the update that adds the alias (the check-then-act
lesson of ledger #2772): racing adds of one alias leave one, and racing registrations of one
scheme leave one owner. `tests/aliases.rs` holds all of this, both races included. Not built: no
item face lists its aliases, a scheme has no transfer, and deleting an item leaves its aliases,
which then resolve to an item that is not found, the way a key stays taken.

## A goal and its arcs: `parent=` and an item's children

`link type=parent` says one item is part of another, and until 0.12.0 only the child said so:
its faces showed `parent:`, and the goal showed nothing, so a hub listing a goal's arcs needed
SPARQL (ledger #1454). Now both ends do:

```text
$ source urn:iki:ledger:items parent=12 status=all
#14  open    no priority set  Arc one
#15  closed  no priority set  Arc two
…
$ source urn:iki:ledger:count parent=12
1
$ source urn:iki:ledger:item:12
#12  open    priority 1  The goal
  …
  child:    urn:iki:ledger:default:item:01m7…
  child:    urn:iki:ledger:default:item:01m8…
```

- **`parent=` on `items` and `count`** takes what `item=` takes (`12`, `#12`, the item's IRI)
  and is subject to `status` like every filter, so `status=all` lists every arc and the default
  lists the open ones. **An unknown parent is not found**, never an empty answer: "no children"
  and "no such item" are different facts. An item of another ledger is refused by name.
- **Every face of an item names its children**, every status: `child:` lines in the plain face
  (only when there are some), `children` in JSON, and in Turtle the `<child> ledger:parent
  <item>` triples themselves, since the vocabulary has no inverse property and one fact should
  have one spelling. A listing's items carry them too: the item object is the same everywhere.
- `tests/children.rs`. On 0.11.1 `parent=` was not an argument, and an unknown argument is
  ignored, so `items parent=1` listed every item.

## Recording what introduced a defect

`link item=2 type=caused-by content=#1` records that defect #2 was introduced by item #1.
It is informational and does not affect readiness. It can cross ledgers under the same
`link-in` grant as `related`, without a mirror. Item faces and link edit history name the target.

A close can also carry `causedBy=#1` or `causedBy=owner/repo#42`; space separates multiple
causes. Item references resolve under the same grants as close evidence. GitHub pull request
shorthand is stored as its `https://github.com/owner/repo/pull/42` IRI. Causes are recorded on
the standing close event and remain in its history across a reopen or deletion of a target.

## Links across ledgers: an edge admitted by `link-in`, mirrored in the target

Since 0.17.0 (ledger #2829) `blocks`, `parent`, `related` and `caused-by` may point at an item of ANOTHER
ledger. A ledger stays a boundary for content; only the edge crosses, and the target ledger learns
the subject's IRI, whether it is open and, from 0.27.9, while it is closed, its standing close
reason and evidence IRIs (so **a reader of this ledger sees a linked party's close reason and
evidence IRIs**), and nothing else:

```text
$ sink urn:iki:ledger:cli:link item=4 content=acme#7 type=blocks      # or content=<acme#7's IRI>
linked cli#4 blocks acme#7
$ source urn:iki:ledger:acme:next
nothing is ready (1 open item excluded: acme#7 blocked by urn:iki:ledger:cli:item:01m6… in the ledger cli)
$ source urn:iki:ledger:acme:item:7                                    # under acme's grants only
 acme#7  open    no priority set  Document the flag
  …
  blocked-by: urn:iki:ledger:cli:item:01m6… (open; in the ledger cli, not readable under your grants)
```

- **The edge** is the subject's: a `ledger:Link` node in the subject's graph (`onItem` the
  subject, `linkType`, `linkTarget`, `committer`, `committedAt`), archived with the subject. An
  edge within one ledger is the plain triple it always was.
- **`urn:cap:ledger:link-in:{target}`** admits it, beside `write` on the subject's ledger, and
  the store's read and write grants for the target's graph (the mirror's update reads and writes
  it). `write:{target}` does NOT stand in: a link in decides what the target's `next` offers, so
  whoever issues grants decides who may add one. It is checked before the object is looked up,
  so a caller without it learns nothing of the other ledger. Unlinking takes the same grants; without the target's store grants a `blocks` or `parent` link or unlink is refused before
  anything changes, naming them, because the edge and its mirror are two writes.
- **The mirror** is a `ledger:Mirror` in the target's graph (`onItem` the target, `linkType`,
  `mirrorOf` the subject's IRI, `subjectOpen`, `linkPresent`, `mirrorVersion`, and from 0.27.9
  `mirrorFormat 2` with `subjectClosedReason` and `subjectEvidence` while the subject is
  closed; `mirrorVersion` stays the subject's event count and the compare-and-set), written by the
  ledger after every link, unlink, close and reopen of the subject. `blocks` and `parent` are
  mirrored; `related` and `caused-by` are not. The target's `next` reads its own graph only and excludes an item
  with an open blocker elsewhere (`blocked_elsewhere` in JSON); a store write cuts its cache like
  any other. The target's item faces show `blocked-by:` and `child:` lines (`mirrored` in JSON, on
  `item:{id}` and, since 0.18.0, on every `items` and `next` row),
  saying "not readable under your grants" when the reader holds no read grant on the subject's
  ledger; the subject's faces show the edge among its `blocks:`, `parent:` and `related:` lines,
  and its JSON and Turtle `items` rows and its JSON `next` rows carry it too (since 0.18.0).
- **Closing or reopening the subject writes every mirror**, so a closer needs the target's store
  grants too; without them the close is refused before anything changes, naming the grants. A
  subject that carries a `blocks` or `parent` link across is not deleted until it is unlinked. Deleting the target
  archives its mirrors with it.
  The recoverable delete checks this on every retry and in its commit condition, so a link
  added while it is deleting cannot leave a mirror pointing at a deleted subject.

★ **Two graphs cannot be one update, so the mirror is a compare-and-set on a version.**
`urn:iki:store:graph-update` changes one graph and its `WHERE` cannot read another, so the
subject's status and the target's mirror are always two writes. What is decided inside the
subject's update is the VERSION: every close and reopen adds a `ledger:StatusEvent` and every
link and unlink a `ledger:EditEvent` in the same update as the change, and the version is the
count of those events. After its update a writer reads the status, the version and the links in
one query, and writes each mirror only when the mirror holds no greater version. Whatever order
the mirror writes land in, the latest snapshot wins; an unlink leaves the mirror with
`linkPresent false` so an older write cannot bring the edge back. `tests/cross_ledger_links.rs`
forces all four races (a close's mirror landing after a whole reopen, and the reverse; a link's
after a close; a close's after an unlink).

⚠ **Not covered, and why**: a process that stops between the subject's update and the mirror's
leaves the mirror at its previous version until the subject's next close, reopen, link or unlink
(a close of an already closed item rewrites it, so that is the repair). The same holds for a
target linked while a close was in flight by a caller whose grants do not reach it; that close
says so in a `⚠ not mirrored:` line. A purge does not check for links across. And a `blocks`
cycle that runs through two ledgers is not refused: each ledger's `next` sees only its half, so
both items are simply excluded, each naming the other.

## The JSON face

`as=application/json` is the machine contract; the plain face is for people and is not a
format to parse. Every document is one compact line carrying `"schema": 1` and, except
for the ledger inventory, `"ledger"`.
**Adding a field does not change the schema number; renaming, removing or retyping one
does.** Absent values are `null`, times are `xsd:dateTime` strings in UTC, and the item
object is the same wherever it appears:

```json
{"schema":1,"ledger":"default","item":{
  "number":12,"display":"#12","iri":"urn:iki:ledger:default:item:01m4…",
  "kind":null,"title":"Fix the thing","body":"It is broken.",
  "status":"open","closed_reason":null,"priority":1,"deferred":false,
  "labels":["rust"],"about":["urn:repo:file:x/src/a.rs"],"key":"urn:roborev:finding:0123…",
  "author":"brian","revision":null,"claim":{"holder":"satellite","purpose":"brief-x"},
  "created":"2026-09-15T00:00:00.000Z","modified":"2026-09-15T00:00:00.000Z",
  "links":[{"type":"blocks","target":{"number":13,"display":"#13","iri":"urn:iki:ledger:default:item:01m5…"}}],
  "children":[{"number":14,"display":"#14","iri":"urn:iki:ledger:default:item:01m7…"}],
  "comments":[{"id":"urn:iki:ledger:default:comment:01m6…","author":"chris",
               "time":"2026-09-15T00:00:00.000Z","text":"looked at it"}],
  "defects":[],"state":"filed","awaiting":null,"raised":null,"omitted":[],"closed_at":null}}
```

`closed_at` is when the item closed: the stored `ledger:closedAt`, in the format of `created`.
It is `null` while the item is open, and for a closed item the ledger holds no date for (one
closed before it stored one, and never backfilled); no other date ever stands in for it, so
unlike `modified` a later comment does not move it. A reopen removes the date, so a reopened
item shows `null`, and an item closed, reopened and closed again shows the second close.
`closed_at_source` is `"import"` when an import principal dated the close at its source
(`close closed-at=`), and absent otherwise. Both are on `item:{id}` and on every row of `items`
and `next` (since 0.28.2, ledger #5285). The plain face of a closed item shows the same date in
a `closed:` line after `updated:`, marked `(claimed)` when it was imported.

`state` is the item's lifecycle state: `filed` when it holds none, and `null` only when an
out-of-band write left it holding several (see "Lifecycle state"). `awaiting` is `dispatcher`
while the item is handed back (see "Handing back"), `person` while its holder's question waits
(since 0.28.2, see "Asking a person"), and `null` otherwise. `awaiting_at` is when that wait began
(the stored `ledger:awaitingAt`), and is absent when the item waits for nobody or no time was
stored. `blocking` is how many open items of this ledger the item blocks, a claimed one included,
and is absent when there are none. Both are on `item:{id}` and on every row of `items` and `next`
(since 0.28.2, ledger #5263). A claim also carries `kind`, `expires`,
`lease` and, since 0.8.0, `principal`: the principal it was taken as, or `null`.

`defects` is empty for every item written through a ledger Sink. When an out-of-band write
left one of its timestamps unreadable or missing, it names that value
(`unreadable dcterms:modified "yesterday"`) and the other timestamp stands in for it in
`created`/`modified` — so both stay `xsd:dateTime` strings. See "Assume an editor got there
first".

| resource | document |
| --- | --- |
| `ledgers` | `{schema, ledgers: [{name, graph, open, ready, total, condition_stuck}]}` — the plain inventory’s rows in name order, filtered by the same read grants; `graph` is the graph IRI, counts are integers, `ready` agrees with an unfiltered `next` for that ledger, and an empty inventory has `ledgers: []` |
| `item:{id}` | `{schema, ledger, item}`, plus `conditions` if declared. An unmet ready condition has `waiting_on` in words. |
| `items` | `{schema, ledger, count, total, offset, items: [item…], unreadable: [{iri, defects}]}` — `count` is the PAGE (`items`' length), `total` how many items the filter admits, `offset` how many the page skipped; `count < total` says the page is not the set. `unreadable` is the plain face's ⚠ footer, as data: the items NOT in `items`. An item listed with a stand-in timestamp carries its own `defects` instead |
| `count` | `{schema, ledger, total}` — `items`' `total` for the same filter, without the page and without the corpus check behind `unreadable` |
| `next` | `{schema, ledger, policy, weighs, generated_at, ready, ranking: [{rank, score, because, item}], excluded: [{why, reason, holder, expires, blocked_by, item}]}` — `why` is `claimed`, `lease-expired`, `awaiting-dispatcher`, `awaiting-person`, `deferred`, `blocked`, `offered` or `ready-condition`. For `ready-condition`, `missing` carries the first row as `{requirement, label, party, why, kind}`. |
| `doctor` | `{schema, ledger, lifecycle, checked_at, checks, problems: [{check, item: {number, display, iri}, detail, remedy, holder, states, expires}]}` |
| `append`, `comment`, `close`, `link` | `{schema, ledger, outcome, item: {number, display, iri}, …}` — `outcome` is `filed`, `existing`, `commented`, `closed`, `linked` or `unlinked`, and only that outcome's own fields follow: `status` and `key` (append), `comment` (comment, and close with a note), `handback` (`set` or `cleared`, a comment that changed a hand-back), `reason` (close), `type` and `target` (link) |

`links` are the item's **outbound** edges — `blocks`, then `parent`, then `related` — and a
target that is not a live item in the ledger has a `null` number. `children` (0.12.0) is the
one **inbound** edge a face carries: the items whose `parent` is this one, every status, sorted
by IRI (see "A goal and its arcs"). The documents are Rust
types in `ikigai_ledger::json`, `Deserialize` as well as `Serialize` and `#[non_exhaustive]`,
so a Rust consumer reads the same type this crate writes and a later field does not break
it. `tests/faces.rs` pins every document as a literal, and pins the plain face byte for
byte as 0.3.0 rendered it — the changes there are a `key:` line in an item's detail, only for
an item that has a key, and (0.12.0) a `child:` line per child, only for an item that has
children.

★ **For the total alone, read `count`, not `items limit=1`** (ledger #1128). Both faces of
`items` that state a total also run the corpus check — since ledger #3255 behind one `ASK` that
skips it over a clean ledger (see "Assume an editor got there first"), and over a ledger
holding an unreadable item two scans of the whole graph — because they show what it finds
(`unreadable`, and the plain face's ⚠ footer). Before that probe, the check was most of what
a one-row listing cost. `count` takes the same filter, parsed by the same function and
counted by the same query, so its number is `total` exactly, and it pays for the count alone.
Measured over a kernel that caches nothing, at 3000 open items (`tests/listing_cost.rs`, run by
hand, on a machine with other builds running, so read the ratios rather than the
milliseconds): `items limit=1 as=application/json` 480 ms debug / 55 ms release, of which the
check alone is 289 / 31 ms; `count as=application/json` 31 / 3.3 ms. Every read here is
cacheable, so these are the cold reads a consumer pays after each write.

## Filter a listing by date

`items` and `count` accept `modified_since=` and `created_since=` with an
`xsd:dateTime`, for example `2026-11-01T18:30:00Z`. Each
selects timestamps at or after the boundary, inclusive. A client should discard
repeats at the boundary so writes in the same millisecond are not lost. The two
arguments can be combined with each other, all other listing filters, and
`ledgers=`. Filtering happens before sorting and paging; `count` answers the
same filtered total. An item without a comparable timestamp for a requested
field does not match. Each boundary must include a time zone, such as `Z` or
`+02:00`; values without a time zone and invalid dates are refused.

```text
source urn:iki:ledger:items status=all modified_since=2026-11-01T18:30:00Z
source urn:iki:ledger:count status=all modified_since=2026-11-01T18:30:00Z
```

A close advances `modified` but removes the item from a `status=open` read. A
client maintaining an open view should request `status=all` and remove closed
items itself. A delete never appears in the listing; the revision token's count
half detects it, so the client must reread. A back-dated import (ledger #2928)
may not appear after the boundary, the same caveat as for the revision token.
These filters currently select over the full matching set; they do not yet turn
the store read into a timestamp range read.

## Filter a listing by priority

`items` and `count` accept `priority=0,1,none`: a comma-separated list of priorities
from `0` (highest) through `4` (lowest), plus `none` for items with no priority set.
An item matches any listed value. `without_priority=2,none` excludes any matching
item. Both arguments narrow the same selection as `labels`, `without`, `status`,
`text`, and every other listing filter, on a single ledger or a `ledgers=` union.
Omitting either argument adds no constraint; if both include the same value, the
exclusion wins. Priority values are separate from labels: a label named `p1` does
not mean priority 1.

Spaces around values are trimmed, and repeated values do not change the result.
Empty entries and unknown values are refused with the argument named and the
sentence `` `p1` is not one of 0, 1, 2, 3, 4, none (no priority set) `` (using the
invalid value). For example:

```text
source urn:iki:ledger:items priority=0,1,none without_priority=1 labels=ready status=open
source urn:iki:ledger:count priority=0,1,none without_priority=1 labels=ready status=open
```

The count is the listing's total for the same filters; paging does not change it.

## Sorting a listing

`items sort=priority,-created` orders matching items by priority, then newest creation.
The comma-separated keys are `priority`, `created`, `modified`, `number`, and `landing`.
A key is ascending unless prefixed with `-`. Unset priority stays last in either direction,
as in `next`. Remaining ties use descending item number, ascending ledger name, then IRI.
The default is still `-modified`, including its existing tie breaks. Empty entries and
unknown keys are refused with `sort` and all five accepted keys named in words.

`landing` is a topological order of the `blocks` graph among the matching readable items:
a blocker comes before the items it blocks. Each step chooses the available item with
highest priority (unset last), then ascending ledger name, number and IRI. `-landing`
reverses that order. A cycle refuses the listing, names the items in or depending on the
cycle, and says how to remove a link or choose another sort. Links to items outside the
filtered readable selection do not participate. Include the ledgers and filters needed
for the landing plan; no unreadable graph is queried to complete it.

Sorting happens before `limit` and `offset`, across a `ledgers=` union as well as a single
ledger. Explicit sorts other than `-modified` read the complete matching set to order it;
they cost more than the default's bounded page query. Plain, JSON and Turtle select the
same page; Turtle is an unordered graph, so triple serialization does not encode row order.
`count` still counts matching items independently of ordering.

A host such as gonk should preserve `sort` in its page URL and pass it unchanged to the
shared listing under the viewer's own capability. For example:

```text
source urn:iki:ledger:items sort=landing ledgers=alpha,beta status=open limit=50 offset=0 as=application/json
source urn:iki:ledger:alpha:items sort=priority,-created as=application/json
```

This library adds no page, column headers or new resource names. Gonk's follow-on can set
`sort` from its column headers and run its page accessibility checks in every theme.

## A listing across ledgers

`items ledgers=alpha,beta` reads the union of the named ledgers. The plural argument
selects the ledgers instead of the resource's bound ledger; without it, the existing
single-ledger listing is unchanged. The singular `ledger` binding still names the resource.
For example, a page or script can read:

```text
source urn:iki:ledger:items ledgers=alpha,beta status=open labels=ready without=blocked text=fix limit=50 offset=0 as=application/json
source urn:iki:ledger:count ledgers=alpha,beta status=open labels=ready without=blocked text=fix as=application/json
```

Every selected ledger uses the same filters. Each read uses the viewer's own capability,
including the store graph grant: a ledger missing either read grant is silently omitted,
without querying it. The resource's bound ledger need not be readable when `ledgers=` is
provided. Names follow the usual ledger naming rules; surrounding spaces are trimmed,
repeated names count once, and an empty name is refused. Readable empty or nonexistent
ledgers contribute no items. A `parent` number is resolved separately within each selected
ledger, following the single-ledger filter's lookup and refusal rules.

The default order is most recently updated first, then descending item number, ascending
ledger name and item IRI for ties; `sort` selects another order. `limit` and `offset` page the combined set, and `total` counts
the whole filtered union. As with a single-ledger listing, updates between page reads can
move rows. With the default order, each graph contributes at most its first `offset + limit`
matching items before the combined page is selected; deep offsets cost more work. Plain rows keep their existing
`alpha#12` display (`#12` for `default`), and Turtle carries the selected page's item triples.

The JSON `items` and `count` documents add `ledgers`, the sorted, unique names that passed
both read-grant checks, including readable empty ledgers. If none pass, this is `[]` and
the result is empty. The existing `ledger` field remains the resource's binding, and each
item's `iri` and `display` identify its own ledger. `ledgers` is absent on a read without
the plural argument, so existing single-ledger documents keep their shape. Comments,
links, defects and totals are read from each row's own graph.

## Leaving bodies and comments out of a list row

A face drawing a list of items shows none of their bodies, comments or attribution, and those
were most of the JSON it read: on one deployment 78% of 200 open items' `items` document, and
87% of 200 review jobs' (ledger #3781). `items` (single-ledger and `ledgers=`) and `next` take
two inputs that shape the JSON face's rows:

- `omit=` a comma-separated subset of `body`, `comments`, `attribution`. Anything else is
  refused (`omit`, naming the three).
- `comments=` `all` (the default, every comment, as before), `last` (only each item's most
  recent comment) or `none`. `omit=comments` means `comments=none`; with `comments=last` it
  contradicts and is refused. (`comments=all` is the declared default, which the kernel
  fills in when it is not given, so beside `omit=comments` it cannot be told from no
  `comments=` and is served as `none`.)

```text
source urn:iki:ledger:items status=open omit=body,comments,attribution as=application/json
source urn:iki:ledger:items ledgers=alpha,beta comments=last omit=body as=application/json
source urn:iki:ledger:next limit=10 omit=body comments=none as=application/json
```

The documents stay schema 1: an omitted `body` is `""`, omitted `comments` are `[]` (or the
one latest comment), and an omitted `attribution` is absent (`null`), on the item and on any
comment shown. Every item now ends with `omitted`, the sorted list of what that row left out,
`[]` when nothing was (every row read without these inputs).
Under `comments=last` it names `comments` only when the item had more than the one shown.

The work left out is not done. `comments=none` (or `omit=comments`) runs no comments query at
all; `comments=last` runs one that answers only the last comment per item, choosing it in
the query (the highest `ledger:itemRevision`, or for an item whose comments all predate
revisions, the latest time and then comment IRI: the order the full list uses, see "Commit
order") rather than reading every comment and dropping the rest.

These inputs shape the JSON face only. The plain face's rows are item lines with no body or
comment in them, and the Turtle face is the items' triples, where a missing body would read as
an item without one; so a shape that leaves anything out is refused on either face
(InvalidArgument naming `as=application/json`), and the defaults are served unchanged.

## Reading one item's comments a page at a time

An item's comments could only be read all together, and an imported item can carry megabytes of
them: a client that bounds its reads (the T3 adapter stops at 2 MiB) could not open one at all
(ledger #5496). Two reads now bound it, since 0.28.6:

- `item:{id}` takes `comments=` with the meaning, default and refusals it has on `items`:
  `all` (the default; without the argument the answer is byte for byte what it was), `last`
  (only the most recent, and the item's `omitted` says `comments` when it had more) or `none`
  (the comments are not read). JSON face only; the plain and Turtle faces refuse `last` and
  `none`. It takes no `omit=`.
- `comment` answers Source: a page of one item's comments, newest first, under the grant that
  reads the item (`read:{ledger}` and the ledger graph's read grant).

```text
source urn:iki:ledger:comment item=12 as=application/json
source urn:iki:ledger:comment item=12 before=urn:iki:ledger:default:comment:01m… as=application/json
```

| argument | meaning |
| --- | --- |
| `item` | the item, in every spelling the comment Sink takes (required) |
| `limit` | at most this many comments, 1 to 250 (default 50) |
| `before` | a comment's IRI, the `next` of the page before: only comments older than it |
| `max-bytes` | at most this many bytes of comments, 1 to 16777216 (default 1048576), each counted as the face writes it; the page ends before the comment that would pass it, and always holds at least one |

The JSON face (`schema` 1) is `ledger`, `item` (its IRI), `total` (every comment on the item),
`comments` (each exactly as the item's own JSON writes it) and `next` (the `before` of the next
page, or `null` at the end). The plain face starts with the count and the order in words
(`#12: 50 of 812 comments, newest first:`), lists each comment as the item's detail does, and
ends `older comments remain: read the next page with before=<iri>` or `no older comments`. The
Turtle face is the page's comments.

- **One order.** A page lists the comments in exactly the reverse of the order the item's own
  document lists them (see "Commit order"), ties included, and `before` is a position in that
  order. A comment written while somebody pages is newer than every page already read, so no
  older comment repeats or is skipped.
- **The page is chosen before any text is read.** One query reads the item's comments' keys
  (revision, time, IRI) in the item's own order, and no text; the page is cut from that list,
  and a second read takes the lengths of the chosen comments' text, without the text. Only
  then are the comments' fields read, their checkpoints included, newest first and a little
  at a time, as many as can fill the page: a comment the lengths already put past `max-bytes`
  is never loaded. Leaving out megabytes of other comments, or hundreds of checkpoints, costs
  their keys, not their text, and twenty comments of 900 KB page as well as twenty short ones.
  `total` is the length of the same list, so it and the pages agree.
- **The ceiling.** Every page reads the keys of all the item's comments, and the store bounds
  each answer (16 MiB by default; a grant can lift it). A key costs about 308 bytes, so an
  item pages up to about 54,000 comments (measured: a 256 KiB bound refused the keys at 850
  comments; `measure_the_ceiling` in `tests/comment_page.rs`). Past it a page is refused as
  InvalidArgument `item`, saying the item has too many comments to page here. A single
  comment larger than the store's bound (a host may set one below a comment's 1 MiB) is
  refused naming that comment, as too large to read here.
- **Data written around the Sink.** A comment with two bodies, two times or two revisions (only
  a write that did not go through this ledger's Sink makes one) is one comment, at the place its
  first row gives it, on the page and in the item's own document alike. A comment whose time
  cannot be read is left out of both, and not counted.
- **What `max-bytes` bounds.** On the JSON face each comment counts the bytes the JSON writes
  for it, every field included (its author, its checkpoint, the escapes of its text), and a
  comma: the answer is at most `max-bytes` plus a small fixed envelope (`schema`, `ledger`,
  `item`, `total`, `next`), except when a single comment is larger than `max-bytes`, which comes
  whole, alone on its page. On the plain face a comment counts its own lines as that face
  writes them, and on the Turtle face it counts its JSON: there `max-bytes` is a guide to the
  page's size, not a limit on the answer.
- `before` naming a comment of another item, or none, is refused (InvalidArgument `before`), as
  are an empty `before=`, a `limit` outside 1 to 250 and a `max-bytes` that is not a whole
  number from 1 to 16777216 (16 MiB, the store's own default bound on one answer). Every refusal says, in its own sentence, that nothing was read. An item
  deleted while its page is read is not found, never an empty page or one that stops early.
- `decision` and `note`, which share `comment`'s code, answer no Source.
- A page is cached on its ledger's graph, like the listings, and recomputed after any write to
  that ledger, a new comment included.

## Searching bodies and comments, several words at once

`text=` matched a case-insensitive substring of the title, and only the title. A collaborator
whose agents search items by what they say ran their own SPARQL instead, one call per ledger
per word, and intersected the words client-side: about 1.1 s on a 3,682-item ledger (ledger
#3803). `items` (single-ledger and `ledgers=`), `count` and `next` take these search inputs:

- `match=` a comma-separated subset of `title`, `body` and `comments` (the body of any
  comment on the item): the fields `text=`, `search=` and `phrase=` look in. The default is `title`,
  so a caller that does not name it gets today's answer. Anything else is refused.
- `search=` space-separated words, each looked for as `text=` is. Every word must match,
  each in any of the `match=` fields (two words may match in two fields), unless
  `search_mode=any`, where one is enough. `text=` stays ONE substring, spaces and all;
  given both, both must match.
- `search_mode=` `all` (the default) or `any`.
- `whole_word=true` matches each term at word boundaries (`REGEX` with `\b`), so `rule` no
  longer matches `ruler`. A term is regex-escaped first: its characters are matched as
  written (`c++`, `a.b`), never read as a pattern.

- `phrase=` requires adjacent words in order within one selected title, body, or comment.
  Letter and number runs form words, punctuation and whitespace separate them, and matching
  ignores case. A phrase can be combined with `text=` and `search=`.

```text
source urn:iki:ledger:items text=parser match=body,comments omit=body,comments as=application/json
source urn:iki:ledger:items ledgers=alpha,beta search="parser panic" match=title,body,comments labels=bug
source urn:iki:ledger:next search="lexer aarch64" search_mode=any match=title,comments whole_word=true
```

These are filters, so they compose with every other one (`labels`, `without`, `parent`,
`about`, `status`, `sort`, the page) and with `omit=` and `comments=`. Comments are read
from the ledger's own graph under the store read grant every listing already needs.

**Indexed search and relevance.** A host can enable the `ikigai-store` `text-index` feature
and enroll the ledger's live graph, `dcterms:title` and `ledger:body`. The ledger checks
index candidates against RDF and uses the scan whenever it cannot use the index.
`items sort=relevance` requires a text, word or phrase query and a ready index for the
selected graphs. It orders matching items by the highest document BM25 score, with titles
weighted 2x and the default listing order breaking ties. A substring match with no indexed
word hit scores zero. Only relevance listings include a numeric `score` in JSON. The
plain footer names the order. Text and phrase filters on `next` leave its policy in charge
of ranking. A purge waits for its enrolled graphs to compact before returning success.

**Where each row matched.** Every JSON row read with a text search gains `matches`, one
`{field, excerpt}` per field that holds a term, in the order title, body, comments: the
excerpt is up to 40 characters each side of the first hit there, `…` where it was cut and
whitespace folded to single spaces, and for `comments` it comes from the oldest comment
holding a hit. It is found from the item's own text, so a row read with `omit=body,comments`
still says why it matched. Read without a search, a row's `matches` is `[]` and is left out
of the served bytes, so those documents are byte for byte what they were (schema 1). The
plain face of `items` adds a line under an item for a body or a comment that matched (`  #1
matched in the body: …`, `  #2 matched in a comment: …`). A title match is the item's own
line, so `text=` over titles adds no line.

**The text first.** A search of bodies or comments starts from those literals, filtered by
the terms, and only then joins them to items; the item pattern comes after. Bodies and
comments share `ledger:body`, so asked for together they are one scan. Written the other way
round, every item and then its comments, the collaborator's query ran past the store's 5 s
budget on a 664-item, 2,454-comment ledger. `tests/text_search.rs` times a search over 4,000
items and 4,000 comments: 0.2 to 0.7 s a read in a debug build on
2026-11-17, `next` the slowest, each asserted under 2.5 s.

## Assume an editor got there first

A ledger whose items can only change through its own `Sink` is not what anyone wants from
durable, inspectable state: the value of a record you can keep is that a human in an editor
— or a merge, or an LLM harness, or a bulk load — can touch it out of band. Here that is
literally true already: anything holding this graph's write grant — or the store's broad one
— can rewrite it without passing through a ledger endpoint. So an **out-of-band write is a
supported path, not corruption**, and three things follow.

**Identity survives editing.** An item's IRI is minted once, from the clock and a sequence,
and then *stored*. It is never derived from the item's content, its number
or its position, so rewriting a title, renumbering, or reformatting in an editor cannot
silently rename the thing. This is the decision that would be worst to retrofit and it is
made here, at the first commit.

**The model is checked on read, not only on write.** A hand edit bypassed the Sink's
refusals, so `urn:iki:ledger:items` runs a corpus check beside the listing: an item typed
`ledger:Item` that is missing anything a reader needs — or carries it in a form the reader
cannot parse, such as a `dcterms:created` written as an `xsd:date` — is **reported**, with
what is wrong, rather than quietly dropped — the worst outcome being work that is neither
visible nor gone. Asking for such an item directly says what is wrong with it, which "not
found" would not. `model::REQUIRED` is the one list both directions use.

★ **The check runs only when a probe says it could find something** (ledger #3255). The corpus
check scans every item, open and closed, whatever the filter and the limit; measured in the
scale round at 10x (11,320 open, 25,000 closed), it was 3.5 s of a 4.0 s `items`. So `items`
first sends one `ASK` (`model::may_have_defects`): is there a typed item without a title or a
status, without a `ledger:number` that is surely an integer, or without a `dcterms:created` or
`dcterms:modified` that is surely a timestamp the reader parses? Over a ledger written through
its Sinks the answer is no, and the check is skipped. Otherwise the check runs and its answer
is the one shown, so the ⚠ footer and JSON `unreadable` are unchanged. The probe is narrower
than the reader on purpose (a timestamp with a `+02:00` offset is readable but not vouched
for), so a value it cannot vouch for costs the full check and is never a missed report.
`tests/unreadable_probe.rs` holds the probe against the check. A COUNT of typed items against
a COUNT of the listed pattern would not do: it compares presence, and `ledger:number
"twelve"` is present.

**And one bad timestamp does not take an item out of the list.** An unreadable or missing
`dcterms:created` or `dcterms:modified` is read as ABSENT, and the other one stands in for it:
created ≤ modified, so a missing `modified` is at least the `created` and a missing `created`
is at most the `modified`, and neither is invented. The item is listed, offered by `next`
(and its `blocks` edges still hold), and readable at its own IRI, and every face says which
value was read around: the item's `defects` in JSON, a `⚠ defect:` line in its detail, a ⚠
footer under `items`, and the value as stored, never the stand-in, in Turtle. Only an item
with no readable timestamp at all, or no readable `ledger:number` (its name on every face,
which nothing can stand in for), is still left out and reported. Any write through a ledger
Sink re-stamps `dcterms:modified`, so the ledger's own path repairs that one; nothing here
ever writes a bad timestamp, so this is only ever an out-of-band edit.

**And a term this crate never writes still has to survive a delete.** Archiving re-serializes
the quads it moves (a scoped update cannot span two graphs, so they go out through a query
and back in as data), which means a hand-written `"étiquette"@fr` keeps its language tag
rather than flattening to a plain literal — a different statement, changed at exactly the
moment it is least recoverable. A **blank node** is the one thing that cannot survive: its
label does not carry through `INSERT DATA`, and archiving it would mint a different node, so
the delete is **refused** with a sentence naming it. Nothing here writes one — everything is
skolemized — so this can only ever be an out-of-band edit, and telling that operator beats
losing an edge.

## What `Delete` does — the part worth arguing about

A ledger that silently forgets is not a ledger. So there are three different acts, and they
are three different resources, because they are three different authorities:

| act | resource | what survives |
| --- | --- | --- |
| **close** | `…:{ledger}:close` | everything. The item is still in the graph, still queryable, and stops blocking what it blocked. This is the normal end of work. |
| **delete** | `Delete …:{ledger}:item:{id}` (`urn:cap:ledger:delete:{ledger}`) | the item's quads, its comments, events, links and the edges pointing at it MOVE to that ledger's own `urn:iki:ledger:graph:{ledger}:deleted`, and so do its session summaries, from the session graph, once the item is gone (they are not in the tombstone's count or hash). Out of every ledger read; still there; recoverable. A **tombstone** stays in the live graph. |
| **purge** | `…:{ledger}:purge` (`urn:cap:ledger:purge:{ledger}`) | only the tombstone. The content is destroyed in both graphs — and an item that was already deleted is purged the same way, found by its tombstone, so a secret deleted first and purged second is really gone. |

The tombstone carries the number, the time, the actor, the reason, the quad count and the
`sig:contentHash` (`sha256:…`) of exactly what was removed — so a later claim about what an
item said is checkable, and a ledger that forgot something still records that it did. The
hash is over sorted triples with their term kinds and datatypes: there are no blank nodes
in this graph, so that IS a canonical form and the heavyweight dataset canonicalization
would buy nothing.

The graveyard is **per ledger**, not shared. One graveyard would be a graph that every
ledger's deletes write into — one graph, one write scope, and therefore a path across the
boundary the rest of this is built to keep closed.

### ★ A delete is several writes, and the window between them has a name

Moving quads from the live graph to the graveyard **cannot be one update**, because a
scoped write can neither read nor write across graphs — that is what makes it a boundary
rather than a filter. So a delete is: read the live quads, write them into the graveyard
(in batches, each under the store's 1 MiB bound on a SPARQL text, since ledger #5513), then
remove **exactly those quads** from the live graph and write the tombstone (those last two
are one update, so *that* pair is atomic). A purge clears the graveyard first, then the
live graph.

⚠ **"Exactly those quads" is the fix for a real loss.** Until 0.2.1 the removal re-ran the
selector, so a comment that landed between the read and the removal was removed without
ever being archived — a recoverable delete that destroyed an acknowledged write, every time
the two raced. Removing the rows that were read makes what the last attempt archived, what
was removed, and what the tombstone hashes and counts one set. (The graveyard may hold more:
rows an earlier attempt archived stay there until a purge, ledger #5527.) And that removal commits only while
nothing beyond those quads matches the item (ledger #2780): a write that lands between the
read and the commit makes the commit match nothing, and the delete reads, archives and
commits again, so the write is archived with the item. Through 0.14.1 it was kept in the live
graph beside the tombstone instead, an orphan that no later purge could reach. A purge
still removes by selector — it is asked to leave nothing of the item — so a write racing a
purge goes with it, except a new comment, event or session summary, which makes the purge
read again (below).

★ **The commit spells no quad** (ledger #5513). Through 0.28.6 it named every quad it removed
twice, once to remove it and once to prove nothing else matched, so an item whose text and
comments passed about 1 MiB could not be deleted at all (five comments of 900 KB were refused at
4,505,868 bytes). Now the store computes, inside the commit, the count of what the item's selector
matches and a SHA-256 over each matched quad's hash, sorted, and the commit removes what the
selector matches only while both equal those of the quads read and archived. The hash of a quad
covers its subject, predicate, object, the object's kind, datatype and language tag. SPARQL does
not promise the order `GROUP_CONCAT` sees, so if a store ever summed them in another order the
digests would differ and the delete would refuse with the item whole, never remove too much. The
same handshake with a purge (ledger #2779) holds over batches: the delete looks for a purge's mark
after its last batch, and takes its whole archive back, batch by batch, if it finds one. Session
summaries move the same way: every batch is in the graveyard before any is removed from the
session graph, so a stop leaves them in one graph or both, never in neither. Every batch that holds
a quad of a comment, an event or a summary also holds the edge that names its item, and a removal in
batches takes those edges last: a purge finds a dependent by that edge alone, so whatever a stop
leaves behind, the next purge destroys.

### What a close and a reopen cost: the item, not the ledger's closed history

A close finds the close that stands (its item's latest status event, when that is a close), and
a close and a reopen number their status event by counting the item's earlier ones. Through
0.20.0 those patterns were `?past a ledger:StatusEvent` and `?standing ledger:status
ledger:closed`, whose only constants are a predicate and a class, so the store's scoped door
copied every status event of the ledger and the status of every closed item into each close and
reopen, at least four quads per closed item: 0.096 s at 1,132 open and 2,500 closed items, 1.18 s
at ten times that, and refused past the 250,000-quad bound at about 62,500 closed items (ledger
#3256, measured in PR 97 by `tests/scale_round.rs`). `backfill-closed-at content=all` copied every
`closedAt` the same way.

Now the item's status events are read first and listed in a `VALUES` beside each pattern on
them, as a delete lists its dependents (below), so a close and a reopen copy the item's own
events. Every operation of the write holds only while the item still has as many dependents under
`{item}:status:` as were read, those the write mints aside, a check anchored on the item. A status
event written between the read and the write (another close or reopen of the same item) refuses
the write whole, and it is made again from a fresh read, up to eight times; past that it is
refused as `Conflict`, naming the item. `tests/close_at_scale.rs` runs close, reopen and backfill
in a ledger past a lowered bound, and `tests/close_race.rs` forces a reopen and a close into that
gap.

### What a delete and a purge cost: the item, not the ledger

Since 0.18.0 (ledger #2922) every read and update a delete or a purge sends names the item, or one
of its dependents (the comments, events and links that hang off it by `ledger:onItem`), in each
pattern. The store's scoped door copies only the quads an update's patterns can match, so it copies
the item and nothing else, and a read looks up those quads and no others. Through 0.17.0 the set was
written `?s ?p ?o . FILTER(…)`, a pattern with no constant in it, so the door copied the WHOLE graph
for a delete's commit and for both of a purge's removals, and refused past 250,000 quads
(`DurableStore::with_max_scoped_copy_quads`): a large ledger could delete and purge nothing, a pasted
secret included.

Measured in a release build on the in-memory store, one run on a shared machine, an item of about 66
quads (ten comments, a label, a link) in a ledger of 996,147 quads with 120,000 in its graveyard
(`cargo test --release --test delete_at_scale -- --ignored --nocapture measure`; the 0.17.0 columns
ran the same test on that release):

| | quads the store copies | peak memory | time |
| --- | --- | --- | --- |
| 0.17.0, default bound: delete | the whole graph, refused at 250,001 | +326 MiB | 0.69 s, refused |
| 0.17.0, default bound: purge | the whole graph, refused at 250,001 | +248 MiB | 1.06 s, refused |
| 0.17.0, bound raised to 2,000,000: delete | 996,147 | +1,940 MiB | 4.04 s |
| 0.17.0, bound raised: purge of the deleted item / of a live one | 120,000 / 996,147 + 120,000 | +148 / +1,107 MiB | 0.75 / 4.67 s |
| 0.18.0, default bound: delete | 67 | +1 MiB | 0.07 s |
| 0.18.0, default bound: purge of the deleted item / of a live one | 66 / 65 | under 1 MiB | 0.07 / 0.08 s |

The bound stays a safety net for an update that really does observe the whole graph (`CLEAR`,
`DROP`, a pattern with no constant): the scoped door still refuses one past it.

⚠ **What listing the dependents costs.** They are read first (one narrow read), then listed in one
`VALUES ?d { … } ?d ?p ?o` pattern, which the store's scoped door narrows to the listed subjects
since ikigai-store 0.3.3 (ledger #2940, #2941), so any number of them copies only their quads. A
dependent written after that read is still caught: its own `onItem` edge points at the item, and
every commit holds only while the item has no dependent it did not list, a check counted once per
update. A recoverable delete then reads and commits again, as for any racing write, and so does a
purge. Only a dependent that is a blank node (which has no name to list, and which this crate never
writes) makes a purge fall back to the 0.17.0 form, which copies the whole graph and works only in a
graph inside the bound; a recoverable delete refuses one, as it always has. Each removal is still
one update, so it is atomic. Since ledger #5513 a recoverable delete's archive is written in batches
under the store's 1 MiB bound, and its commit spells no quad: it lists the dependents twice (to
check them and to remove them), each under a `PREFIX` for its namespace (about 35 bytes), and checks
that they are exactly the ones read by a count and a digest of their IRIs rather than a third list.
So an item deletes with 10,000 dependents, whatever their text (tested in
`tests/delete_past_limit.rs`); 14,000 were refused.

⚠ **The graveyard is touched first and the live graph last, deliberately: the live graph is
the commit point.** Every read here looks at the live graph and none looks at the graveyard,
so a process that dies before the commit, between two archive batches included, leaves the item **entirely present and
undeleted**, with all or part of a copy already archived that no reader can see. A reader never observes a
half-deleted item — it sees the item, whole, until the moment it does not. And the state is
*re-runnable*, not merely recoverable: each archive batch is `INSERT DATA` of quads the graph
may already hold, and a store is a set, so issuing the same delete again converges. The
other order would have put the window on the side where a crash destroys data.

⚠ The one wrinkle: if an item is *edited* between an interrupted delete and its retry, the
graveyard ends up holding the union of both versions. The tombstone's hash then covers the
retry's quads, which is what was actually removed and is the honest answer; the archive is
a superset of it.

★ **A guarded delete that misses leaves its archive** (ledger #5526). A delete given
`if_digest` (or another guard) whose commit lost to an edit, and whose guard no longer holds,
is refused, and what it archived stays in the graveyard, as it does for a delete refused after
too many tries. No reader shows the graveyard while the item is live. Through 0.28.6 it took
its archive back, in a write of its own after the read that decided it, so an unguarded delete
could archive the same quads, commit and answer "recoverable" in between, and then lose most of
them from both graphs: 12 of 23 quads, a comment among them, in the forced order of
`tests/guarded_delete_archive.rs`. What stays behind: quads edited away after that archive (an
old title, say) may remain in the graveyard, beside the item while it is live and beside its
archive once it is deleted. A purge of the item leaves none of them, live or deleted: it clears
everything in the graveyard that names the item. The other take-back stays: a recoverable delete
that finds a purge's mark after it archived removes what it archived. It cannot remove quads
another delete still owes as recoverable: the mark is written only by a purge of that item, after
every delete that could commit, and that purge was asked to destroy exactly that archive and
clears the graveyard itself.

★ **A retry keeps its last attempt's archive too** (ledger #5527). A delete whose commit lost
to a write reads the item again and archives what it read. Through 0.28.6 it first took out of
the graveyard what its last attempt archived and its new read no longer held, a write decided
by that read: if the item was edited back to those quads and another delete archived them,
committed and answered "recoverable" in between, the removal then lost them from both graphs
(the item's old title, in the forced order of `tests/guarded_delete_archive.rs`). Now a retry
adds to the archive and takes nothing back, as a guarded delete that misses does, so the
graveyard may hold quads the item had before the racing write, beside what the tombstone
counts. A purge of the item leaves none of them.

⚠ **A delete therefore needs write authority over two graphs** — the ledger's and its
graveyard's — and a purge needs to READ the graveyard too, because it finds and counts what
an earlier delete archived. The grant table below says so per verb.

**Why purge is a resource and not a `purge=true` argument.** A flag could only be enforced
at runtime, and an action that enforces a scope it does not declare makes the manifold lie —
worse than the converse. Declaring both scopes on one action would demand purge authority
for every ordinary delete. The authority difference gets its own IRI, exactly as
`ikigai-store` gives each SPARQL form its own.

## Selection: `next` is a resource, and its policy is a seam

Two stages, kept apart:

1. **The ready set is deterministic and is a query**: open, unclaimed, not deferred, not
   blocked by an open item, plus the caller's label / `about` / level / drain / state filters. No policy is
   involved, and most of the value is here. ⚠ **"Blocked", the cycle check and leverage
   are computed over EVERY open item, and the filters narrow afterwards** — a blocker
   without the filter's label still blocks, and a ledger of any size is read whole. Until
   0.2.1 both were computed over the filtered pool, loaded through a listing's 500-row
   bound, so a filter or a long backlog could make blocked work look ready.
2. **The order within it is policy**, and that is the part people disagree about.

Each policy is a **resource** — `urn:iki:ledger:policy:{name}` — so the manifold advertises
which orderings exist and `Meta` says what each one weighs. Two ship:

- **`priority-recency`** (the default) is **kata's own rule**, reimplemented so behavior can
  be *diffed* against the tool being replaced: any priority beats none, lower wins, ties go
  to the most recently updated.
- **`leverage`** is the one kata cannot express: 10 points per open item unblocked
  **transitively**, `(5 − priority) × 4` for priority, and up to 10 for age so nothing
  starves. Finishing a blocker converts several unready items into ready ones, and a
  priority sort cannot see that at all.

A host supplies its own with `space_with_policies(…)` — the `CachePolicy` shape, configured
at execution time rather than compiled in. The first registered policy is the default; an
empty list refuses at boot, where the manifest is.

★ **`next` is cached until the ledger changes OR its policy's answer could, whichever is
first.** A write cuts the store's threads, but the passage of time cuts nothing, and reading
the clock records no dependency — so until 0.2.1 an idle ledger served `leverage`'s day-zero
age points indefinitely. `OrderingPolicy::valid_until` says until when a policy's answer
holds: `priority-recency` never reads the clock (cached until a write, as before), `leverage`
holds until the next day boundary of an age it prints, and a host policy that does not
implement it is **never** served from cache — the safe default, since only the policy knows
what it does with `now`. Measured over 500 open items in a debug build: a cached `next` reads
in ~15 µs before and after; a recomputation costs ~12 ms, paid once per day under `leverage`
and on every read under a policy that does not say.

Two things that were designed in rather than discovered later:

- ⚠ **A `blocks` cycle makes the ready set silently empty**, which is indistinguishable from
  a finished backlog. `next` walks the open subgraph by hand and **refuses, naming the
  cycle** (`#3 → #7 → #12 → #3`) and the command that breaks it. A SPARQL property path can
  say *whether* there is a cycle but not *which*, and a refusal that cannot name it leaves
  the operator exactly where the silent empty answer did.
- ★ **The answer can say why.** `text/plain` gives the ranking with the policy's reasons;
  `as=text/turtle` gives a `ledger:Selection` graph — policy, ranked items with scores and
  reasons, and every *exclusion* with its reason. "Do this next" that cannot be interrogated
  gets overridden and then ignored.

The optional `excluded=all|count|none` controls exclusions on both `next` resources.
`all` is the default and retains the existing answer. `count` groups exclusions by
`claimed`, `lease-expired`, `awaiting-dispatcher`, `awaiting-person`, `deferred`, `blocked`,
`ready-condition`, or `offered`;
only reasons with a nonzero count appear. Plain text gives a labeled count per reason.
JSON replaces `excluded` with an `excluded_counts` object. In Turtle, each
`ledger:exclusionCount` links the selection to a `ledger:ExclusionCount` node named
`{selection}:exclusion-count:reason:{reason}` with `ledger:reason` and `ledger:exclusionSize`.

`none` omits the exclusion section on all three faces. When nothing ranks, both compact
plain answers still say how many open items were excluded or that no open items match
the filter. Both give the policy and what it weighs. Ranking and readiness are unchanged.
Compact modes load only the fields needed to determine readiness for excluded items.
See [measurements at 50,000 open items](docs/next-excluded-modes.md).

⚠ **Selection OFFERS; it never authorizes.** `next` naming an item is an affordance. Acting
on it still requires the actor's own capability, checked by the kernel at that action.

### Asking one step for its work: `drain=` and `state=`

Since 0.18.0 (ledger #2865) `next drain=<name>` admits only the open items whose current state's
`ledger:drain` is `<name>`, and `next state=<state>` only those in that state. So a step of a loop
can ask what is waiting for it without labeling anything:

```text
$ source urn:iki:ledger:next drain=review-gate
 1.    #1  open    priority 1  Review the schema change
    p1 — priority 1; last updated 2026-09-15T00:00:43.000Z

policy: priority-recency (weighs priority, recency, number)
ready: 1   excluded: 1
  not #2: blocked by #3
$ source urn:iki:ledger:next drain=triag
invalid argument `drain`: `triag` is not a drain of the lifecycle `kata-flight` this ledger uses; one of triage, review-gate, ship (see `urn:iki:ledger:lifecycle:kata-flight`)
```

- ★ **They apply the way `labels=` does: after blocked items, cycles and leverage are computed over
  the whole ledger.** A filter chooses which items you are asking about and never changes what ranks
  them. A blocker in another state still blocks, a candidate is credited for what it unblocks in
  another state, and a cycle anywhere still refuses. The answer is the unfiltered ranking with the
  other items taken out (`tests/next_state_filter.rs`).
- **`filed` counts.** An item that holds no `ledger:state` is in `filed`, so `drain=triage` and
  `state=filed` admit it. A state in flight has no drain, so only `state=` asks about one.
- **A drain may be shared.** It admits every state that names it. Given both, an item must satisfy
  both, and a pair no state satisfies is the usual `nothing is ready` sentence.
- **Each value is judged against the lifecycle of the ledger being asked**, from the arguments
  alone, before anything is read. An unknown name or an empty value is refused with a sentence
  naming the lifecycle's drains or states, and a value that cannot be read is refused too, so neither
  is read as "no filter". The contract's `one_of` is the union across the lifecycles a host configured,
  as the state Sink's is, because one contract describes every ledger. So a value the contract accepts
  can still be refused by the ledger it was sent to.
- ⚠ **An item whose current state cannot be said is admitted by no filter**: two `ledger:state`
  values, a literal, or a value this lifecycle does not declare. The unfiltered `next` still offers
  it, it still blocks what it blocks, and the doctor reports it (`two-states`, `unknown-state`).

## Lifecycle state: one value, moved by one update

kata-flight keeps an item's place in its shipping loop in `lifecycle:*` labels, "at most one" by
convention, and moves it by removing one label and adding the next. This ledger has label add
and label remove too. Since ledger #3672, only one of two concurrent removals of the same
label succeeds; the other caller must stop on `NotFound` (`tests/lifecycle_state.rs`). The
two writes still leave a gap with no lifecycle label, and a crash in that gap leaves the
item unrouted. An atomic transition needs its own state resource:

```text
$ source urn:iki:ledger:item:12:state
filed
$ sink urn:iki:ledger:item:12:state from=filed to=queued
#12 queued (was filed)
$ sink urn:iki:ledger:item:12:state from=filed to=reviewed
conflict: #12 is in `queued`, not `filed`. A transition is a compare-and-set: …
```

- **One value or none.** An item holds at most one `ledger:state`, and an item that holds none
  is in the state named **`filed`**, so absence is a state with an owner and not a residue.
- **A transition is a compare-and-set in ONE store update.** `to=` and `from=` are both
  required; the update's `WHERE` holds only while the item is in exactly `from`, and with no
  solution the `DELETE … INSERT` does nothing. The store holds its write lock across one
  update's evaluation and insert, so an interrupted transition leaves the old state or the new
  one, never both and never neither, and of two writers moving one item out of one state
  **exactly one wins and the other gets a typed `Conflict` naming the state the item is in
  now**. The update cannot report whether it applied, so it writes a receipt
  (`ledger:stateToken`, minted per transition) and reads it back; a read of the state alone
  could not tell two racers apart when both asked for the same `to=`. Twenty rounds of that
  race run in memory and five on RocksDB.
- **A state outside the lifecycle is refused** (`InvalidArgument`, naming the legal ones)
  before anything is read. `from=X to=X` is answered `unchanged` without a write, because a
  no-op update still invalidates every cached read of the ledger. A refused transition writes
  nothing, not even `dcterms:modified`.
- **A move the lifecycle does not declare is refused** (`Conflict`, naming the lifecycle and every
  legal move from `from`), also before anything is read, when the lifecycle declares any move. See
  "A lifecycle may declare its moves".
- `content=` is an optional note, recorded as a comment when the item moves; `as=application/json`
  answers `{schema, ledger, item, lifecycle, state, in_flight, drain, since, outcome, from}`.
- `close` does not touch the state, and the state does not touch `close`: they are different
  facts, and a loop that wants an item closed AND out of the flight asks for both. A closed
  item refuses a transition into an in-flight state with a `Conflict` naming the item, close
  reason, and close time. The compare-and-set checks status atomically with state. Reopen
  the item before entering flight; a transition to a state outside flight is still allowed.

### Lifecycles are resources

`urn:iki:ledger:lifecycle:{name}` is a small Turtle document: the states in order, which are
**in flight** (worked under a claim) and, for every state that is not, the **drain** that owns
an item parked there. One ships built in, **`kata-flight`**:

| state | in flight | drain |
| --- | --- | --- |
| `filed` (no `ledger:state`) | no | `triage` |
| `queued` | no | `review-gate` |
| `reviewed` | no | `ship` |
| `resolving` | yes | — |
| `refining` | yes | — |
| `shipping` | yes | — |

The state names are kata-flight's; the drain names are ours. A state's IRI is
`urn:iki:ledger:lifecycle:{lifecycle}:{state}` and that IRI is what `ledger:state` holds, so a
state from another lifecycle can never pass for one of this one's. A host brings its own the
way it brings its own ordering policies:

```rust
let config = ikigai_ledger::SpaceConfig::default().lifecycles(
    Lifecycles::new(vec![Lifecycle::kata_flight(), Lifecycle::parse(MY_TTL)?])
        .assign("acme", "my-lifecycle"),
);
let space = ikigai_ledger::space_with(config);
```

**One lifecycle per ledger, fixed by the host** — the first registered, unless `assign` names
another — where an ordering policy is chosen per request. A policy only orders an answer; a
lifecycle decides which values a state may hold, and two of them in one ledger would let two
writers disagree about what is legal. `Lifecycle::parse` refuses, at boot, every shape the
state resource relies on not having: a state whose IRI is not `{lifecycle}:{name}`, duplicate
names or orders, a state outside the flight with no drain, a state in flight with one, a
lifecycle that does not declare `filed` first, a `ledger:movesTo` that is not a move between
two of its states, and a document that does not say its one version.
Each state's `rdfs:label`, `ledger:order`, `ledger:inFlight` and optional `ledger:drain`
must have one literal value when present. Multiple values are refused rather than choosing
one, and a nonliteral drain is refused rather than treated as absent.

### A lifecycle may declare its moves

Since 0.18.0 (ledger #2863) a state may list where an item can go from it, with `ledger:movesTo`,
repeatable:

```turtle
<urn:iki:ledger:lifecycle:gated:filed> a ledger:LifecycleState ;
    rdfs:label "filed" ; ledger:order 0 ; ledger:inFlight false ; ledger:drain "triage" ;
    ledger:movesTo <urn:iki:ledger:lifecycle:gated:queued> .
```

When a lifecycle declares **any** move, the state resource refuses every `(from, to)` pair it does
not declare, and the plain face of the lifecycle ends each state's line with `moves to: …`
(`moves to: nowhere` for a state an item cannot leave):

```text
$ sink urn:iki:ledger:item:12:state from=filed to=done
conflict: The lifecycle `gated` declares no move from `filed` to `done`, so nothing was written. From `filed` it allows moves to `queued` (see `urn:iki:ledger:lifecycle:gated`)
```

- **A `Conflict`, not an `InvalidArgument`.** Each argument is a good state of this lifecycle, and
  it is the state machine that says no, as it does when a closed item asks to enter flight. A state
  the lifecycle does not have is still `InvalidArgument`.
- **Checked from the arguments alone**, before anything is read or written, so an undeclared pair
  gets this answer about an item that does not exist as well. That one check holds for the write
  that follows because the compare-and-set pins the item to `from`: if a racer moves the item after
  the check, the transition is the usual `Conflict` naming where the item is now, and no undeclared
  move happens. `tests/lifecycle_moves.rs` forces that schedule.
- **`from=X to=X` is not a move**: it needs no declaration, and is answered `unchanged` as ever. A
  state may not declare a move to itself.
- **A lifecycle that declares no moves behaves as it always did**: any state may move to any other,
  and its plain face does not change.
- **The built-in `kata-flight` declares none.** gonk's dispatcher and workers make no state move
  today: they claim, comment and close. What does move state is gonk's kata importer, from `filed`
  straight to whichever of the five states a kata label names, and this crate's doctor tells people
  to move an item out of flight from wherever it stands. A table that kept all of that legal would
  refuse almost nothing, and a narrower one would break the importer.
- `Lifecycle::parse` refuses, at boot and with a sentence, a move to a state the lifecycle does not
  declare (another lifecycle's included), a move that is not an IRI, a move to the state itself, and
  a move on anything that is not one of its states. That last one would otherwise vanish in silence,
  and, if it were the only move, would turn enforcement off.
- `close` and `reopen` do not move state, and an importer's history records what happened elsewhere
  as history only, so neither is checked against the moves.

### A state event names the lifecycle's version

Since 0.18.0 (ledger #2864) every transition's edit event records the version of the lifecycle
document the move was checked against, as `ledger:lifecycleVersion`, in the update that makes the
move. So when a document changes, an old event can still say which document allowed it. The version
comes from the document: its `owl:versionInfo`, or a `ledger:lifecycleVersion` on the lifecycle if
the document has none.

```turtle
<urn:iki:ledger:lifecycle:gated> a ledger:Lifecycle ;
    owl:versionInfo "2" ;
    ledger:hasState <urn:iki:ledger:lifecycle:gated:filed> , <urn:iki:ledger:lifecycle:gated:doing> .
```

⚠ **A lifecycle must say its version.** `Lifecycle::parse` refuses, at boot and with a sentence, a
document with no version, with more than one, with one that is not a literal or not one line with
something on it, and a `ledger:lifecycleVersion` on anything but the lifecycle. A host with its own
lifecycle adds one line when it upgrades. Refusing is what makes "every transition" true: an event
with no version can only be older than the term. The built-in `kata-flight` is version `1`.

The version is whatever text the document says. Nothing here compares versions or orders them, and
nothing notices a document that changed and kept its version, so change it with the document's states
or moves. A host loads one document per lifecycle at a time, so the version an event records is the
one the host was running.

**Renaming a state takes two versions**, and items move across by ordinary transitions:

1. Version 2 declares both names and a move from the old to the new. With `ledger:movesTo`, it can
   also stop anything else from entering the old name.
2. Move each item with `from=old to=new`. Each event records version 2.
3. Version 3 drops the old name. The events keep it, and the history still reads
   `state queue to backlog`, because the name comes from the IRI the event holds.

```text
$ source urn:iki:ledger:item:1:history
#1: 3 event(s)
2026-11-01T09:00:00.000Z  state filed to queue  lifecycle version 1  by urn:iki:gonk:client:aaaa
2026-11-02T09:00:00.000Z  state queue to backlog  lifecycle version 2  by urn:iki:gonk:client:aaaa
2026-11-03T09:00:00.000Z  state backlog to doing  lifecycle version 3  by urn:iki:gonk:client:aaaa
```

An item still in the old name when version 3 loads cannot be moved by the state resource, because
`queue` is no longer a state to name. The doctor reports it as `unknown-state`, and it takes one
SPARQL update over the ledger's graph, so check with the doctor before dropping a name.
`tests/lifecycle_version.rs` walks the whole sequence across restarts over one durable store.

- **An event from before 0.18.0 has none**, cannot be given one, and says so: the plain history ends
  its object with `no lifecycle version recorded (written before 0.18.0)`, and JSON has
  `"lifecycle_version": null`.
- **Only a state event this ledger wrote speaks of one.** On any other event, the field is absent
  from JSON and the plain line does not mention it.
- **An importer's history carries none.** Its events were not checked against this ledger's lifecycle,
  so a batch naming `ledger:lifecycleVersion` is refused, and an imported state event's line and JSON
  do not mention one.

## Claims: a lease, a kind, and a takeover

```text
$ sink urn:iki:ledger:claim item=12 lease=30m <<< "kata-ship/0abc1234"
#12 claimed by kata-ship/0abc1234 at epoch 1 until 2026-10-09T15:30:00.000Z
$ source urn:iki:ledger:next
…
  not #12: lease expired: claimed by kata-ship/0abc1234 until 2026-10-09T15:30:00.000Z
$ sink urn:iki:ledger:claim item=12 takeover=true from=kata-ship/0abc1234 <<< "kata-ship/9fff0000"
#12 taken over from kata-ship/0abc1234 by kata-ship/9fff0000 at epoch 2
```

- **Every take is one guarded store update** (since this release; until now a claim was
  read-then-write, and two claimants could both read the item free and both write). The update
  holds only while the item is free or already this holder's, and the holder is read back: of
  two claimants racing for one item, exactly one holds it and the other gets a `Conflict`
  naming them. Claiming again as the same holder renews the claim and its lease.
- **`lease=`** (`90s`, `30m`, `2h`, `1d`, or an `xsd:duration` like `PT30M`) records
  `ledger:leaseExpires` from the **kernel's** clock, so a test pins expiry without sleeping and
  an as-of corridor can ask who held what when. Omit it for a claim held until released.
- ★ **An expired lease is never silently free.** The claim stays. `next` excludes the item with
  `why: "lease-expired"`, the holder and the expiry, and a cached `next` (and doctor) holds
  only until the earliest running lease ends, because that moment changes the answer with
  nothing written. A plain claim on it is a `Conflict` that says how to take it, and the only
  way to take it is **`takeover=true from=<holder>`**: a compare-and-set against that holder,
  so of two takers exactly one wins. A live lease, or a claim with no lease, is never taken
  over; it is released (`delete …:claim`), which is the deliberate act.
- **The claim's kind**, `machine`, `agent` (since 0.11.0, ledger #1329) or `person`, is in the
  JSON face (`claim.kind`) and in the graph (`ledger:claimKind`). The doctor reports a
  machine's or an agent's claim on an item that is not in flight, naming which, and leaves a
  person's hold alone. An agent acting for a person is stamped `agent`: the hold is the
  agent's, and only a person's own hold escapes the doctor.
- ★ **A close releases the claim** (since 0.7.0, ledger #1147). Closed work is held by nobody;
  until 0.7.0 a close left the claim in place, so a closed item went on showing under
  `items holder=` and a machine's claim on it was the doctor's orphan. The release is in the
  same store update as the close, and it is recorded: a comment `Closed while claimed by
  <holder>; the claim is released.` (attributed to the closer's `author`), `released <holder>`
  at the end of the plain answer, and `"released": "<holder>"` in JSON. Reopening does not
  restore it; whoever picks the work up again claims it.
- ★ **And the close's update decides what it did, not the read before it** (since 0.14.1,
  ledger #2764). Only the update that finds the item open records the close (its
  `ledger:StatusEvent` and `closedAt`), and only one that finds a claim records the release,
  naming the claim it found. Concurrent closes of one claimed item record one close and one
  release; the others are verdict edits, answered `closed #12 (done); it was already closed,
  so only the verdict changed` and `"already_closed": true` in JSON. A claim that lands
  between a close's read and its update is released and recorded like any other.
- ★ **And so does the reopen's** (ledger #2766). Only the update that finds the item closed
  records the reopen (its `open` status event), clears the close fields and the hand-back,
  and sets it open. Reopening an open item changes nothing and says so: `#12 was already
  open, so the reopen changed nothing` (or `…, so the reopen only added the note` when it
  carried one). Concurrent reopens of one closed item record one reopen, and a close and a
  reopen at once leave one of the two orders.
- **And it can say what closed it** (since 0.18.0, ledger #2842): `evidence=<iri>`, repeatable, on
  that close's status event. See "Evidence on a close".
- ★ **And a closed item cannot be claimed** (since 0.11.1, ledger #1419). A claim, a renewal
  and a takeover on a closed item are each refused with a `Conflict` naming the item and its
  state; until 0.11.1 a claim took it, and the held-closed state the close had just removed
  came back. The store update carries the same condition, so a claim racing a close does not
  land either. Reopen the item first if there is more to do.
- ★ **The holder is the caller's PRINCIPAL when there is one** (since 0.8.0, ledger #1199). When
  the claimant's capability carries a principal (`urn:cap:principal:<iri>`, minted by the host's
  door: gonk's QUIC door names every client `urn:iki:gonk:client:<fingerprint>`, its HTTP door
  the signed-in passkey), the claim records it as `ledger:claimPrincipal` beside the holder's
  name, which stays the free-text label every answer prints. From then on the claim is that
  principal's:
  - **a release of it needs a capability that ACTS AS that principal**, with `from=` or
    without it, or the dispatcher's override (`close:{ledger}` or `write:{ledger}`, which root
    holds). Anyone else is `Denied`, so **one worker cannot release another's claim by spelling
    its name**, nor by leaving `from=` off. Until 0.8.0 a holder was only free text and the
    claim grant released anyone's claim (`tests/holder_principal.rs` is the reproduction);
  - **another principal claiming or renewing under the same name is a `Conflict`**: "the same
    holder" means the same name AND the same principal;
  - **a takeover of an expired lease is unchanged** (`from=` names the holder it takes from) and
    records the taker's principal.

  **A host without principals behaves exactly as 0.7.0 did**: no principal is recorded, a holder
  is free text, and the claim grant releases any claim. The same goes for a claim taken without
  one (root, or before 0.8.0): any claim-grant holder may release it, and a principal renewing
  it under its name adopts it. ⚠ The collaboration layer's mirror, which holds claim and comment
  and never close, releases the claims IT took (they carry its principal) and no longer a
  claim a worker took directly as itself; that one is the worker's, or the dispatcher's.
- ★ **`from=<holder>` makes a release a compare-and-set** (since 0.7.0, ledger #1178): it
  releases only while that holder still holds the claim, in one guarded update, and otherwise
  is a `Conflict` that releases nothing. A worker releasing "its" claim after a takeover no
  longer drops the new holder's. Since 0.8.0 `from=` may name the holder by its label or by the
  principal it was taken as. **A release without `from=` keeps working** for the claim's own
  principal (and for any caller on a claim taken without one); for someone else's claim it is
  the dispatcher's override. A worker should always send `from=`.
- ★ **`renew=true` renews and never takes** (since 0.7.0, ledger #1178). A plain claim by the
  same holder takes a FREE item, so a worker whose claim was released, or taken over and then
  released, silently re-acquired the item on its next heartbeat. With `renew=true` the claim
  must be held by that holder right now, or the answer is a `Conflict` saying it changed hands
  or was released; an expired lease still held is still held, and renews. A worker's
  heartbeat should always send it. It cannot be combined with `takeover=true`.

```text
$ sink urn:iki:ledger:claim item=12 renew=true lease=30m <<< "worker-1"
#12 renewed by worker-1 at epoch 2 until 2026-10-09T16:00:00.000Z
$ delete urn:iki:ledger:claim item=12 from=worker-1
#12 released
```

### Waiting for a held item without repeated claim refusals

Ledger #3711 reported 19 refused claim attempts while another worker held a shared item.
That behavior is reproducible, but a host can already wait for a release through the kernel's
cut feed (`Kernel::listen`, `CutListener::wait`). The wait parks a future and the write wakes
it; no repeated claim requests are needed. `tests/claim_feed_wait.rs` checks this with a real
store, including a scoped reader. This crate binds no long-poll feed endpoint: a host exposes
its feed transport. `wait=` is not a declared claim argument and does not make a claim wait.

For an embedding host, these are the store threads to watch:

```rust,ignore
let spec = ikigai_core::ListenSpec::new()
    .exact(ikigai_store::graph_thread("urn:iki:ledger:graph:default"))
    .exact(ikigai_store::GRAPH_UPDATE_THREAD)
    .exact(ikigai_store::UPDATE_THREAD)
    .exact(ikigai_store::LOAD_THREAD);
let listener = kernel.listen(spec, &feed_capability)?;
```

The graph thread covers scoped writes to this ledger. The other threads cover reads that
also depend on the shared graph-update thread, broad store updates and loads. Watching only
the item's IRI misses releases: the release writes the store and cuts its threads, rather
than writing the item resource itself. Other writes can wake this listener too.

Use this sequence in the host, or its equivalent snapshot-and-cursor feed protocol:

1. Establish the listener before reading `source urn:iki:ledger:item:12 as=application/json`.
   Read and claim under the caller's capability. A scoped listener needs
   `urn:cap:kernel:listen` and hears invalidations only for cached reads under that **same
   capability**, not another capability with the same principal. Its initial snapshot needs
   the host feed's synchronization protocol: registering alone cannot guarantee notification
   for a change during a first read that has not yet entered the cache. A host already
   listening with root authority hears matching cuts even without cached reads; keep that
   listener inside the host and expose only the caller's authorized item reads.
2. If the item is open and `item.claim` is `null`, attempt the ordinary guarded claim once.
   A concurrent claimant can still win; a `Conflict` means read again and resume waiting.
   If the item is closed, stop: a close releases its claim but does not make it claimable.
3. While another holder owns it, await the feed rather than sending another claim. Bound
   every wait by the earlier of the requested wait deadline and the caller's remaining run
   budget. Keep one absolute deadline across notifications and retries; an unrelated write
   must not restart the timeout. The host races `listener.wait()` against its runtime timer
   and cancellation, checks the deadline again before issuing a claim, and drops the listener
   when the request ends. `CutListener::wait()` alone has no timeout.
4. On a notification, read the item again before deciding to claim. Read again after a feed
   reconnect or a batch with `dropped > 0` too. A notice is a hint to resynchronize, never
   proof that the item is free. A release between a completed read and the call to `wait()`
   is already queued; it does not require another release to wake the waiter.

**Expiry needs a timer, and never authorizes takeover by itself.** The lease ending does not
write anything or cut a thread. If the caller explicitly wants to consider an expired lease,
wake at `item.claim.expires` as well as the overall deadline, re-read the holder and expiry,
and send `takeover=true from=<holder>` only when explicitly requested. Otherwise keep waiting
for release within the original deadline. The dispatcher's `lapse` sweep does write and wakes
the feed, but records the lapse without releasing the claim. A plain claim after that wake
still refuses; it must not silently become a takeover.

**The feed does not provide FIFO acquisition; the claim queue does.** All interested listeners
can wake on the same release, and without a queue the first guarded claim to land wins,
regardless of listener registration order. For first asked, first served, join the item's
claim queue (next section): the release then offers the item to the first waiter, and only it
may claim until the offer ends.

### A fair claim queue: waiters as a resource, offers on release

Since 0.26.4 (ledger #4455; the design and its measurements are
[`docs/design/fair-claim-queue.md`](docs/design/fair-claim-queue.md)). A lane that wants a held
item joins its queue, renews its place while it waits, and claims when it is offered the item:

```text
$ sink urn:iki:ledger:wait:item:12 content=lane-b ttl=3m poll=120s
#12 waited for by lane-b: place 1 of 1, until 2026-11-26T17:03:00.000Z; held by lane-a
$ delete urn:iki:ledger:claim item=12 from=lane-a        # lane-a releases
#12 released
$ source urn:iki:ledger:wait:item:12
#12: 1 waiting; offered to lane-b until 2026-11-26T17:02:30.000Z
  1. lane-b, asked 2026-11-26T17:00:00.000Z, place until 2026-11-26T17:03:00.000Z, offered
$ sink urn:iki:ledger:claim item=12 content=lane-c       # anyone else is refused
Conflict: #12 is offered to lane-b until 2026-11-26T17:02:30.000Z: it was released while waiters were queued, …
$ sink urn:iki:ledger:claim item=12 content=lane-b       # an ordinary claim, the next epoch
#12 claimed by lane-b at epoch 2
```

- **A place** is a `ledger:WaitPlace`, `{item}:wait:{seq}`, with `ledger:waitsOn`,
  `ledger:waiter`, `ledger:waiterPrincipal` (from the capability, never an argument),
  `ledger:askedAt` (the kernel clock), `ledger:waitSeq` (per item, never lower) and
  `ledger:waitExpires`, plus `ledger:waitPoll`. Joining again with the same label and principal
  renews the place and keeps its order. A place that is not renewed within its `ttl` (default 3
  minutes, at most an hour) is skipped at once by every read and guard, an offer to it included,
  whether or not a sweep has run; `sink …:offers` deletes lapsed places in batches of 128. A
  place grants no authority, unlike a lease.
- **The offer** is written by the release, in its own update, whenever a live waiter exists:
  `ledger:offeredTo`, `ledger:offerExpires` and `ledger:offerAfterEpoch` on the item. It lasts the
  waiter's `poll=` plus 30 seconds, at least 60 seconds and at most 5 minutes, so a waiter that
  only polls still sees it. While it stands, the claim's guarded update refuses anyone else
  (`Conflict`, naming the waiter and when the offer ends). An empty queue writes nothing: a free
  item nobody waits for is claimed exactly as before.
- **An offer nobody takes passes on.** Its waiter leaves the queue (it may join again, at the
  end) and the next live waiter is offered the item; with no live waiter left, the item is free
  for anyone. The write comes from the next claim, join or leave on the item, or from the
  dispatcher's `sink …:offers` when nobody is acting, but the claim guard, `next` and the queue's
  read all decide by this one rule before it is written, so they always agree.
- **The dispatcher's override.** A claim under `close:{ledger}` or `write:{ledger}` passes a
  standing offer to another waiter, as the dispatcher can already release anyone's claim. It is
  an ordinary grant (the next epoch), so the offer is void, and its claim event names the place
  it passed as `ledger:overrodeOffer`.
- **Closing an item** removes its offer and every place on it, in the close's own update.
- **A join on a free item** that nobody else is offered claims it at once, through the claim
  resource, and answers as the claim does (`lease=` and `purpose=` pass through).
- **Leaving** (`delete …:wait:item:{id} from=<holder>`) follows a release's principal rules:
  the waiter's own principal, or the dispatcher's override (`close:{ledger}` or
  `write:{ledger}`), which is also how a dispatcher reorders a queue.
- **`next`** leaves an item with an offer (the effective one, as above) out for everyone but its waiter, with
  `why: "offered"`, the waiter as `holder` and the end as `expires`; `next waiter=<holder>`
  (with the waiter's principal) sees it ranked as usual.
- **Fencing.** A hand-off is an ordinary claim, at one more than the released epoch; the old
  holder's `epoch=` writes are refused. An offer is void once the item's epoch has moved past
  `offerAfterEpoch`, so another grant that happened first can never be used to take a later
  epoch. Leases, takeovers and `lapse` are unchanged: a queue acts only on a free item.
- **What it does not do.** A queue makes waiting fair and quiet, not short: at the measured
  loads the longest wait is the same as with a wake. Splitting the mutex or changing the plan's
  shape is what shortens waits. `items` and the doctor do not show queue length yet.
- ⚠ **`wait` and `offers` are reserved ledger names** (the reserved-word rule above): an
  existing ledger named `wait` or `offers` becomes unreachable through the short forms on
  upgrade, as `stalled` and `lapse` did in 0.23.0. Rename such a ledger before upgrading.

### ★ A claim carries a fencing epoch, and a stale holder's writes are refused

Since 0.20.0 (ledger #3205). A lane that stalls past its lease, is taken over, and then wakes
was stopped from acting on authority it had lost only by convention (renew just before acting);
a hand-back sent after the lease was lost landed like any other. Now:

- **Every grant of a claim and every takeover sets the claim's epoch to one more than the item's
  previous epoch** (`ledger:claimEpoch`, from 1); a renewal by the same holder keeps it. The
  epoch is never retracted, not by a release and not by a close, so it never goes down: a claim
  taken after a release still counts up. It is decided inside the claim's own guarded update,
  so of concurrent takeovers exactly one lands and the item has exactly one current epoch.
- **The claim answer and the item's faces carry it**: `… claimed by <holder> at epoch 3`, the
  same in `renewed by` and `taken over from`; an `epoch:` line in the plain detail while the item
  is claimed; `claim.epoch` in JSON (`null` for a claim taken before 0.20.0); and
  `ledger:claimEpoch` in Turtle, claimed or not.
- **Anyone who may read the ledger can ask whether an epoch is current**, without the holder:
  `source urn:iki:ledger:claim item=12 epoch=2` answers `current`, `superseded` (naming who holds
  the item now, and at which epoch) or `unclaimed`; `as=application/json` gives `state`,
  `holder`, `principal`, `current` and `highest`. An epoch above any the item has granted was
  never anyone's, and is refused (`InvalidArgument`).
- **A holder's writes about the item take `epoch=`**: `comment` (and with it a hand-back),
  `close`, a claim (renewal or takeover) and a release. Given and not current — the item is held
  at another epoch, or by nobody — the write is refused as a `Conflict` naming the current holder
  and epoch, and **nothing is written**. The check is a clause of the write's own store update,
  so a takeover that commits between a worker's read and its write is still refused
  (`tests/claim_epoch.rs` forces that schedule for each of the five writes). **Without `epoch=`
  nothing changes.** A worker should send the epoch its claim answered with on every one of them.

```text
$ sink urn:iki:ledger:comment item=12 handback=true epoch=1 <<< "done, see the PR"
Conflict: #12 is held by kata-ship/9fff0000 at epoch 2, not epoch 1: a write fenced with `epoch=` lands only while that claim is current, so nothing was written
$ source urn:iki:ledger:claim item=12 epoch=1
#12 epoch 1 is superseded: held by kata-ship/9fff0000 at epoch 2
```

The refusal is an `Error::Conflict` with that sentence; when no claim holds the item it says
`#12 is not claimed (its last claim was epoch 2), so epoch 1 is not current and nothing was
written`. It becomes a typed refusal kind once ledger #1475 lands.

### ★ The kind is the HOST's to stamp, and a direct embedder owns that

`claim` declares **no `kind` argument and ignores one if it is sent**: a kind the caller could
choose would let a machine pose as a person to escape the doctor. The kind comes from a
function the host gives the space, which sees the invocation (what the host's own door put on
the request, and the capability), never a caller's choice:

```rust
let stamper: ClaimKindStamper = Arc::new(|inv| match inv.inline_str("principal") {
    Ok(p) if is_a_person(p) => ClaimKind::Person,
    Ok(p) if is_an_agent(p) => ClaimKind::Agent,
    _ => ClaimKind::Machine,
});
let space = ikigai_ledger::space_with(SpaceConfig::default().claim_kind(stamper));
```

**The default stamps every claim `machine`**, the kind the doctor reports on, so a host that
never decides cannot let anything escape it; the cost is that a person's hold reads as an
orphaned machine claim until the host stamps properly. ⚠ **A stamper is only as good as what it
reads**: gonk's reads the `principal` its door stamps on every request, which works because the
door OVERWRITES that argument. A host whose door merely fills it in when absent has handed the
choice back to the caller. A claim taken before kinds existed carries no `ledger:claimKind`; the
JSON face says `null` and the doctor reads it as a machine's.

## Who wrote it: a committer and a verified or claimed author

Every item, comment and tombstone a write creates records who made it the way git does (ledger
#2827):

- **`ledger:committer`**: the one principal (`urn:cap:principal:<iri>`) the writer's
  capability carried, as the host's door minted it, and **`ledger:committedAt`**, the kernel
  clock. Neither is an argument, so a caller cannot supply either. A capability with no
  principal (root, a host whose door mints none) records the time and no committer.
- **`ledger:author`**: optional. With no `author=` the committer is the author, and that
  author is **verified**. An `author=` is accepted only when it names the committer, a
  principal the committer acts for (`prov:actedOnBehalfOf` in the host's participants graph),
  or, when the committer is an import or sync principal (typed `ledger:Importer` there), a
  foreign actor. The last two are **claimed**. `ledger:authorSource` says which:
  `committer`, `delegate` or `import`. Anything else is refused with the reason and the remedy.
- **Authored dates**: only an import principal may send `created` and `modified` when filing,
  and `created` on a comment, a link or a state move (since 0.18.0, ledger #2934), and on an
  unlink, a label or unlabel, a defer or resume, an about or unabout, an item edit and a reopen
  (since 0.18.0, ledger #2939), as
  `xsd:dateTime`s no later than the import. They go into
  `dcterms:created` and `dcterms:modified`, so ranking tie-breaks imported items as their
  source did, marked `ledger:createdSource` / `ledger:modifiedSource` `"import"` beside the
  true `ledger:committedAt`. Any other caller that sends a date is refused, and told why.
- **Which writes move `modified`, and how** (since 0.18.0, ledger #2928, #2934, #2939): a write
  that carries a claimed date (a comment's `created=`, a close's `closed-at=`, and the `created=` of
  the link Sink and its Delete, within a ledger or across ledgers, of the state Sink, and of the
  label, defer, about, item edit and reopen Sinks and the Deletes beside them) sets the item's
  `modified`
  to the LATER of its current value and that date, marked `ledger:modifiedSource "import"` and
  recorded in `ledger:claimedModified`, so an importer that files with the source's `modified` and
  then replays the item's past leaves it at the source's value. Every other write, an importer's
  undated one included, stamps the kernel's time, and the claim holds only while `modified` still
  equals `ledger:claimedModified` (#2932); an item written before 0.18.0, which has none, reads its
  `modified` as claimed while it is earlier than the commit. An imported history (`…:history`)
  touches no item at all.
- **A dated link or state move** (ledger #2934): `created=` on the link Sink or the state Sink is
  held to `closed-at=`'s rules (an `xsd:dateTime`, no later than now, no earlier than the item's
  filing; for a link, since ledger #2939, no earlier than its target's filing either, read under
  the caller's grants, which a link needs anyway to reach its target) and lands as the edit
  event's `dcterms:created`, marked `ledger:createdSource "import"` beside the true
  `ledger:committedAt`; a link across ledgers carries it on its link node too, and a state move on
  the state's entry (`since`) and on a note. The event is NOT history only: it
  changed the item, so it counts toward a mirror's version, and the mirror a link across ledgers
  writes lands as an undated link's does (the mirror carries the subject's open bit, not the date).
  Its history line reads `(claimed)` and its JSON carries `committed`, without `imported`.

The host names the participants graph with `SpaceConfig::participants(graph)`. It is read
through the store's narrow door with the caller's own capability, so a delegate or an importer
needs that graph's read grant; writing as yourself reads nothing. Without one, the only author
a principal may name is itself, and nobody may claim a date. Who may claim whom is enrollment
data in that graph, not a capability per pair.

```text
  filed:    2020-01-02T03:04:05.000Z (claimed) by urn:example:github:user:octocat
  updated:  2020-02-03T04:05:06.000Z (claimed)
  author:   urn:example:github:user:octocat (claimed by an importer)
  committer: urn:iki:gonk:client:importer at 2026-11-01T18:30:00.000Z
```

The JSON face carries the same as `attribution` on an item and on a comment (`author_status`
`verified` or `claimed`, `author_source`, `committer`, `committed`, `claimed_dates`). ⚠ A
write without a principal still records `author=` as the free text it always was; every face
reads that as claimed (`claimed, free text`). `tests/attribution.rs` has one test per path.

### A lapsed lease is recorded once, listed, and can be routed to a person

Since ledger #3709. A worker whose connection drops stops renewing, its lease runs out, and the
claim stays: `next` excludes the item as `lease-expired` and the doctor reports it, but until now
nothing RECORDED the lapse, so an item's history showed the claim and then nothing, "which items
stalled, and how often" was not a query, and recovery happened outside the ledger. Now:

```text
$ source urn:iki:ledger:stalled
default: 1 stalled item(s), the oldest lapse first
#12 Ship it: held by kata-ship/0abc1234 at epoch 1, whose lease ran out at 2026-10-09T15:30:00.000Z; the lapse is not recorded yet
remedy: the holder resumes (`sink urn:iki:ledger:claim item=<n> renew=true`), …
$ sink urn:iki:ledger:lapse
default: recorded 1 lapse(s)
  #12 Ship it: held by kata-ship/0abc1234 at epoch 1, whose lease ran out at 2026-10-09T15:30:00.000Z; labeled needs-person
$ source urn:iki:ledger:item:12:history
…
2026-10-09T15:31:00.000Z  lapse kata-ship/0abc1234 at epoch 1, whose lease ran out at 2026-10-09T15:30:00.000Z
```

- **`…:{ledger}:stalled`** (read) lists every open item still held on a lease that has run out
  and not handed back to its dispatcher (`ledger:awaiting`), the lease that ran out first
  leading, with the holder, its epoch, when the lease ended, and whether the lapse is recorded
  yet. It is computed from the claims as they stand, so an item is listed from the moment its
  lease ends, swept or not, and its cached answer holds only until the earliest running lease
  ends, as the doctor's does. `as=application/json` gives `{schema, ledger, checked_at,
  stalled: [{item, title, holder, principal, kind, epoch, lapsed, recorded}]}`.
- **`…:{ledger}:lapse`** (Sink, the dispatcher's `close:{ledger}` or `write:{ledger}`) records
  each lapse not recorded yet as a `ledger:LapseEvent` on its item (see the table below), and
  answers one line per lapse it recorded. JSON: `{schema, ledger, checked_at, route_label,
  recorded: […], already_recorded}`.
- ★ **Who notices: the dispatcher's tick.** A lease runs out at an instant nobody asks about,
  and the ledger acts only when asked. A sweep on read would make cached reads under the read
  grant write; the next claim attempt comes only when someone already wants the item, which is
  what a stalled item lacks, and its takeover already records a release. gonk's tick already runs
  on a schedule under the dispatcher's grant, so it sends `sink …:lapse` each tick, and that is
  the detector.
- ★ **Written once.** Each lapse is one store update whose `WHERE` holds only while the item is
  open, not handed back, still held on that same run-out lease, and has no lapse event for it
  yet. Concurrent sweeps, or a sweep every minute, record each lapse once
  (`tests/lapse.rs`). A lapse is its item and the lease end it records (`ledger:lapsedAt`), so a
  holder that renews after a lapse and lapses again records a second.
- **A route to a person, off by default.** `SpaceConfig::lapse_label("default", "needs-person")`
  makes the sweep add that label to the item in the same update as the event, with its own label
  edit event, so the recovery is queued where `items labels=needs-person` finds it and counted in
  the history. Per ledger; a label the grammar refuses panics at
  configuration. A ledger with no route records and lists, and changes nothing else.
- **Nothing is released, and no resume verb is added.** The remedies are the ones that already
  carry the epoch: the same holder resumes with `claim renew=true` (an expired lease still held
  renews, at its epoch), or another takes it with `claim takeover=true from=<holder>`, which
  raises the epoch so the stale holder's fenced writes are refused. Either ends the stall.
- ⚠ **`lapse` and `stalled` are now reserved ledger names.**

## Commit order: a per-item revision the store allocates, never a clock

An item's comments, its history, `comments=last` and the hand-back a session summary attaches
to are in **commit order** (ledger #4199). Through 0.26.0 they were in authored-time order,
`dcterms:created` then IRI, and `created` is the clock of whichever kernel wrote the record: two
hosts with skewed clocks writing to one store could list a later comment first, attach a
session summary to an older hand-back, or show a release before the claim it ended
(`docs/research/clock-ordering.md`, `tests/skew_research.rs`).

Now every comment and every claim, release, lapse, status and edit event carries
`ledger:itemRevision`, an integer the **store** allocates in the same update that writes the
record: the item's own `ledger:itemRevision` (its latest) raised by one, starting at 1. The
store applies one update request as one transaction under its write lock, so whichever write
commits second takes the next number, whatever any host's clock says. It is in the graph, so a
restart continues it, as it continues item numbers. A write that its guards refuse (a fence, a
taken key, a deleted item) allocates nothing, and nor does a replay.

- ⚠ **Per item, never a clock.** Revisions order the records of ONE item. Two items'
  revisions are unrelated: do not compare them, and do not order a listing across items by
  them. Item listings keep their `modified`/`created` sorts, which remain wall time.
- **Wall time is kept**, for display, source chronology and the UTC daily counts:
  `dcterms:created` is the authored time (an importer may claim it) and `ledger:committedAt`
  the committing kernel's clock. Neither orders anything above.
- **Legacy records keep today's order, labeled approximate.** A record written before ledger
  #4199, or one an import principal recorded afterward as history only, has no revision, and
  none is invented for it. Such records list first, in the old order (created, then IRI), then
  every record with a revision by revision: a legacy record was committed before its item's
  first revision was allocated, so the two groups keep commit order between them. Within the
  legacy group the order is as approximate as it always was.
- **A status event's `ledger:eventSequence` is unchanged**: it still numbers an item's status
  events for the daily counts and close evidence.

### What a client sees

The JSON face stays `"schema": 1`: the change is additive. A comment (in `item:{id}`, `items`,
`next`) and a history event gain `item_revision`, the record's revision, and a record read back
with none gains `"order": "approximate"`. A write's own answer (`commented`, `noted`, a close's
note) carries neither, since it is rendered before the store allocates the revision. The plain
and Turtle faces have no new text; the plain face lists in the new order.

A client on the old shape sees the same fields, and ignores the two new ones. What it may
notice is **order**: on an item written from hosts with skewed clocks, or with an imported
comment whose claimed date is old, comments and history now come in the order they were
committed rather than the order their stamps sort in, and `comments=last` names the last one
committed. A client that wants source chronology sorts by `time` (a comment) or `at` (an
event) itself.

- ⚠ **One Rust API change**: `model::Comment` gains a public field, `revision`. It is not
  `#[non_exhaustive]`, so code outside this crate that builds a `model::Comment` with a struct
  literal must add the field. Nothing else public changes.

## Who worked on it: claim, release, hand-back and edit events

A claim is current state: a release or a close retracts `claimedBy` and the rest, so until
0.15.0 the graph forgot who had worked on an item the moment it closed, and a status event
said when an item closed but never who closed it. Now each of these writes records its "who"
as a node of its own (ledger #2819), so "what did this agent do" is a query over the events:

| event | written by | carries |
|---|---|---|
| `ledger:ClaimEvent` `{item}:claim:{id}` | a first claim, or a takeover (never a renewal) | `claimedBy` (the holder label), `claimPrincipal`, `claimKind`, and `takeoverFrom` on a takeover |
| `ledger:ReleaseEvent` `{item}:release:{id}` | a release (by the holder or a dispatcher), a close, a takeover, when there was a claim | the released claim's `claimedBy`, `claimPrincipal`, `claimKind` and `claimedAt`, and `releaseReason` `released`, `closed` or `takeover` |
| `ledger:LapseEvent` `{item}:lapse:{id}` (ledger #3709) | the dispatcher's sweep, `sink …:lapse`, once per lapse | the lapsed claim's `claimedBy`, `claimPrincipal` and `claimKind`, `lapsedEpoch`, and `lapsedAt`: when the lease ran out. The claim is not released |
| `ledger:EditEvent` `{item}:edit:{id}` | `label`, `link`, `defer`, `item:{id}:about`, an item edit, a `state` transition | `editKind`: `label`, `unlabel`, `link`, `unlink`, `defer`, `resume`, `about`, `unabout`, `edit` or `state`, and what it changed (below) |
| `ledger:StatusEvent` (since 0.14.0) | a close or a reopen | now also its committer |
| `ledger:handedBackBy` on the hand-back comment | `comment handback=true` | the holder label of the claim the hand-back found |

Every event carries `onItem`, `dcterms:created`, `ledger:committedAt` and, when the capability
carried a principal, `ledger:committer`: the releaser of a release, the closer of a close. The
model is the one "Who wrote it" describes, with no second one beside it.

- ★ **Each event rides the update that makes its change, under the same guard.** No new check
  then act: a claim that loses its race writes no claim event, so concurrent claims of one free
  item leave one, and a release with `from=` that finds the claim changed hands records nothing.
- **The holder label is what tells two workers apart that share a principal** (both lawnboy
  workers share one QUIC principal). The claim event keeps it after the release, and a
  hand-back records it in `ledger:handedBackBy`.
- **Events hang off their item** by `onItem` and are skolemized beneath it, so a delete, an
  archive and a purge own them as they own comments and status events. No property they carry
  has an `rdfs:domain`, so a reasoner does not take an event for an item.
- **A renewal records nothing**: the claim it extends already has its event.

```sparql
# How many items has each holder claimed, in one ledger, whatever is still claimed now
PREFIX ledger: <https://ikigai-rs.dev/ns/ledger#>
SELECT ?holder (COUNT(DISTINCT ?item) AS ?items) WHERE {
  GRAPH <urn:iki:ledger:graph:default> {
    ?claim a ledger:ClaimEvent ; ledger:claimedBy ?holder ; ledger:onItem ?item .
  }
} GROUP BY ?holder
```

### What an edit changed, and an item's history

Since 0.18.0 (ledger #2841) an edit event names its object, because the state and the labels are
replaced in place and nothing else remembers them:

| `editKind` | carries |
|---|---|
| `label`, `unlabel` | `editLabel`: the label |
| `state` | `stateFrom`, `stateTo`: the states before and after, as IRIs (`filed` included, though an item in it holds no state), and `lifecycleVersion`: the version of the lifecycle it was checked against (see "A state event names the lifecycle's version") |
| `link`, `unlink` | `editLinkType`: the link predicate, and `editTarget`: the other item's IRI, possibly in another ledger |
| `about`, `unabout` | `editTarget`: each target IRI |
| `edit` | `editField`: the name of each field changed (`title`, `body`, `priority`, `revision`, `about`), never its value |
| `close` | since 0.27.9, a close that finds the item already closed (a verdict edit or an evidence join): `closedReason` and each `evidence` IRI the close sent. The history reads it like a close: `close wontfix, evidence …`. A first close has its status event instead; an import does not take this kind |

- ★ **Decided inside the update, never read and then written.** A transition's `stateFrom` is what
  its compare-and-set's `WHERE` bound, so the events of an item's transitions form one unbroken
  chain whatever races (`tests/edit_event_objects.rs` forces two).
- **An object means something changed.** Each is guarded by the change it records. Sending a
  title it already has still writes its event (every accepted write has a who) and names no
  object. Removing a label the item does not have is refused and records no event. A query
  over objects counts only real changes.
- **An event written before 0.18.0 has no object** and cannot be given one: nothing kept it.
- **`editTarget` is history, not an edge.** A delete takes the edges pointing at its item, but an
  event on another item keeps naming the deleted item's IRI, as a tombstone does. An item's own
  events go with it.

`…:item:{id}:history` shows them all under `read:{ledger}`, in plain text and JSON, in commit order
(see "Commit order" below):
each claim, release, close and reopen as well as each edit. It names the other item of a link
across ledgers by its IRI, which the link already shows this ledger's readers, and looks up
nothing else of it; the target's history has no event for a link it only mirrors.

```text
$ source urn:iki:ledger:item:12:history
#12: 3 event(s)
2026-11-01T09:00:00.000Z  label bug  by urn:iki:gonk:client:aaaa
2026-11-01T09:05:00.000Z  state filed to queued  lifecycle version 1  by urn:iki:gonk:client:aaaa
2026-11-01T09:06:00.000Z  edit title, body  by urn:iki:gonk:client:aaaa
```

```sparql
# When did item N leave state S
PREFIX ledger: <https://ikigai-rs.dev/ns/ledger#>
PREFIX dcterms: <http://purl.org/dc/terms/>
SELECT ?when ?to WHERE {
  GRAPH <urn:iki:ledger:graph:default> {
    ?item ledger:number 12 .
    ?event ledger:onItem ?item ; dcterms:created ?when ;
           ledger:stateFrom <urn:iki:ledger:lifecycle:kata-flight:queued> ; ledger:stateTo ?to .
  }
} ORDER BY ?when
```

```sparql
# When was label L removed
PREFIX ledger: <https://ikigai-rs.dev/ns/ledger#>
PREFIX dcterms: <http://purl.org/dc/terms/>
SELECT ?when ?who WHERE {
  GRAPH <urn:iki:ledger:graph:default> {
    ?item ledger:number 12 .
    ?event ledger:onItem ?item ; dcterms:created ?when ;
           ledger:editKind "unlabel" ; ledger:editLabel "wip" .
    OPTIONAL { ?event ledger:committer ?who }
  }
} ORDER BY ?when
```

### An importer's close date

An import principal (`ledger:Importer`, as in "Who wrote it") may send `closed-at=` on `close`:
an `xsd:dateTime` no later than now and no earlier than the item's filing. It dates `closedAt`
and the `StatusEvent` that `counts` reads, so the daily series places the close on its source
date, and both are marked `ledger:closedAtSource "import"`; the event's `committedAt` keeps the
true time of the write. Anyone else sending it is refused with the reason and the remedy:

```text
`closed-at=2026-01-05T10:00:00Z` refused: only an import or sync principal may claim an
authored date, and urn:iki:gonk:passkey:dispatcher is not an import or sync principal
(ledger:Importer in <urn:collab:participants>). Send it without `closed-at`, and the ledger
stamps the time itself
```

### An importer's history

Since 0.18.0 (ledger #2843) an import principal can bring an item's history across, not only its
dates. `…:{ledger}:history` takes one item's events as Turtle: `item=` names the item, and `content`
holds up to 128 events and 512 KiB. A batch is recorded whole or not at all.

```turtle
@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix dcterms: <http://purl.org/dc/terms/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

<urn:kata:event:01JZ> a ledger:EditEvent ;
    dcterms:created "2020-02-03T00:00:00Z"^^xsd:dateTime ;
    ledger:author <urn:example:github:user:octocat> ;
    ledger:editKind "label" ; ledger:editLabel "bug" .
```

```text
$ sink urn:iki:ledger:acme:history item=1 < events.ttl
acme#1: imported events recorded 3, already recorded 1; history only, so the item itself did not change
$ source urn:iki:ledger:acme:item:1:history
acme#1: 4 event(s)
2020-02-03T00:00:00.000Z (claimed)  imported label bug  by urn:example:github:user:octocat (claimed by an importer)  committer urn:iki:gonk:client:importer
2020-02-04T00:00:00.000Z (claimed)  imported state filed to queued  by urn:iki:gonk:client:importer
```

- ★ **History only.** No write here names the item as a subject, so its state, labels, claim, status
  and `modified` stay as they are, and so do its faces, `next` and the daily counts. An imported
  `link` writes no edge and no mirror. To change the item, write the change itself.
- ★ **It moves no version.** A mirror's version counts status and edit events (#2829), and that
  count leaves out imported ones. So an import writes no mirror, and the next real close or link
  lands on the version it would have without the import. An imported status event carries no
  `eventSequence` and does not count toward the next one, so a real close keeps its number, its
  evidence goes on the real close, and `counts` never reads the imported one. A query that wants
  only what happened in this ledger filters on `ledger:eventKey`, which only an imported event
  carries (a link or a state move dated at its source, #2934, carries `ledger:createdSource` too,
  and did happen here); a query over `eventSequence`
  sees real status events alone.
- **Marked the way 0.15.0's claimed dates are**: `ledger:createdSource "import"` beside the true
  `ledger:committedAt` and the `ledger:committer` the door stamped. `ledger:author` (optional, an
  IRI) says who did it at the source, marked `ledger:authorSource "import"`. In JSON an event says
  `imported`, `source_id`, `author` and `committed`.
- **The date rules are `closed-at=`'s**: no later than now and no earlier than the item's filing,
  for `dcterms:created` and a release's `ledger:claimedAt`.
- ★ **A re-send changes nothing.** An event's subject is its id at the source, kept as
  `ledger:eventKey` under the rules of a comment's key (ASCII letters, digits, `-`, `.`, `_`, `~`,
  `:`, at most 256 characters) and unique in the ledger, whichever item it is sent for and whatever
  else it says. It is checked inside the update, so concurrent re-sends record it once, and a batch
  that is all re-sends is answered without a write. A delete frees its events' ids with them.
- **Closed shapes, checked before the write.** Each class and each `editKind` names every term it
  takes, and any other term is refused by name, so a batch cannot set `eventSequence`, `committer`
  or `onItem`. Each `editKind` needs the object an 0.18.0 edit would name (`defer` and `resume` have
  none), and `editField` names a field, never its value. A value is stored as given and never
  fetched: an `editTarget` or `evidence` need not resolve. A string on more than one line is refused,
  since a history prints one line per event. Events of one moment read in the batch's order.
- **Bounded before it is parsed**: bytes first, then the store's nesting scan. A blank node is
  refused, since it could not be re-sent as the same event. A batch whose update would pass the
  store's 1 MiB bound is refused by name.
- **Anyone else is refused, and told what to do**, before the batch is parsed:

```text
only an import or sync principal may record past-dated history, and
urn:iki:gonk:passkey:dispatcher is not one (ledger:Importer in <urn:collab:participants>). Write
the change itself instead (claim, release, label, link, state, close, reopen), and the ledger
records its event as it happens
```

⚠ **At scale.** Measured in a release build on the in-memory store, one run on a shared machine
(`cargo test --release --test imported_history -- --ignored --nocapture measure`):

| 30,000 events, batches of 100 | on 300 items | on one item |
| --- | --- | --- |
| import | 4.9 s (about 6,100 events a second) | 4.7 s |
| triples in the graph after (about 9 an event) | 273,602 | 270,014 |
| `next` (one item, no events: 6 to 11 ms) | 23 ms | 6 ms |
| item read, plain / JSON | 10 ms / under 1 ms | 56 ms / 15 ms |
| `items` / `counts` / `doctor` | 75 / 3 / 23 ms | 26 / 1 / 17 ms |
| a re-sent batch of ten | 15 ms | 6 ms |
| `close` / `reopen` of an item | 177 / 374 ms | 496 / 613 ms |

At ledger #2922's profile, in one ledger: 3,690 items, 10,940 comments and 33,000 past events,
the share of one ledger of 4,200 items, 12,461 comments and about 37,600 events in all (`cargo test
--release --test imported_history -- --ignored --nocapture profile`):

| 33,000 events on 3,690 items, with 10,940 comments | |
| --- | --- |
| import: items and comments one write each, events one batch of 8 or 9 an item | 3.9 s / 22.7 s / 9.6 s (about 3,400 events a second) |
| triples in the graph after | 447,332 |
| `next`, first / again (cached) | 100 ms / under 1 ms |
| item read / `items` | 4 ms / 98 ms |
| `counts` | 5.0 s |
| `close` / `reopen` / another `close` | 160 / 286 / 147 ms |
| `delete`, then `purge` of the deleted item, at the default bound | 6 ms, 3 ms |
| `purge` of a live item, at the default bound | 5 ms |

Some limits of the store's are easier to reach with this much history. None loses data, and each
is refused with a sentence naming its bound:

- **A graph past 250,000 quads deletes and purges as any other since 0.18.0** (ledger #2922): their
  updates copy the item, not the graph, and the 447,332-triple ledger above deleted and purged at the
  default bound. Through 0.17.0 it refused every `delete` and `purge`. Since ledger #2941 that holds
  for an item with any number of comments and events (500 are tested); 0.18.0's first form fell
  back to copying the whole graph past 250 and was refused there (see "What a delete and a purge
  cost").
- **An item's delete is bounded by reading it, at 16 MiB, and no longer at 1 MiB** (ledger #5513). Through 0.28.6 a
  delete inlined every quad it moved into one update, about 3 KB an event, and the store takes
  1 MiB: an item with more than about 340 events, or about 1 MiB of comments, could not be deleted.
  Now the archive is written in batches and the commit carries a digest instead of the quads, so
  what bounds a delete is the list of the item's dependents in its commit (10,000 fit, 14,000 were
  refused). A purge inlines no text, and took an item of 5,000 events in a graph inside the copy bound.
- **An item past the store's 16 MiB answer is deleted and purged, read in parts** (ledger #5527).
  Through 0.28.6 a delete and a purge read every quad of the item in one answer, and the store
  refuses one over 16 MiB to any caller without `urn:cap:store:answer:*`: an item with 20 comments
  of 900 KB could be neither deleted nor purged under the published grants, a pasted secret
  included. Now, when that one read is refused, the item is read in parts of about 3 MiB of text,
  by ranges of its subjects in a fixed order; a write between two parts makes the commit's count
  and digest differ, and the delete reads again. A purge counts what the graveyard holds instead
  of reading it, and removes the item's session summaries by name. No grant is asked for. What
  remains:
  - one subject (the item itself, one comment, one event) whose quads alone pass 16 MiB is
    refused by name. This crate writes none: each write is under the store's 1 MiB bound;
  - the sizes read has a row per subject, so past 100,000 subjects (the store's row bound) it is
    refused; the list of dependents in the commit refuses far sooner (14,000);
  - an item with a blank node among its quads (never written by this crate) reads in one answer,
    as before, and is refused past 16 MiB;
  - a recoverable delete still reads the item's session summaries' text in one answer, to archive
    them: summaries of one item past 16 MiB refuse its delete, after the item left the live graph,
    and a purge then destroys them. A purge reads none of their text.
- **An item with somewhere between 5,000 and 7,500 events cannot show its history.** The answer
  passes the store's 16 MiB bound for an ordinary caller. A query with `LIMIT` still reads them. At
  30,000 events on one item, a delete and a purge refuse, on the list of its dependents.

### Evidence on a close

Since 0.18.0 (ledger #2842) a close says what closed it. `evidence=<iri>` on `close`, repeatable,
is recorded as `ledger:evidence` on that close's `ledger:StatusEvent`, in the same update as the
close, beside the close's `ledger:closedReason`, so a reopen, which takes the reason off the item,
leaves both on the event.

```text
$ sink urn:iki:ledger:cli:close item=12 evidence=https://github.com/o/r/commit/abc evidence=https://github.com/o/r/pull/9
closed cli#12 done (2 evidence)
$ sink urn:iki:ledger:cli:close item=13 reason=duplicate evidence=cli#12
closed cli#13 duplicate of cli#12
$ source urn:iki:ledger:cli:item:13:history
cli#13: 1 event(s)
2026-11-01T09:00:00.000Z  closed duplicate of urn:iki:ledger:cli:item:01M…  by urn:iki:gonk:client:aaaa
```

**The role is read, never stored:** from where it hangs and the target's kind. A commit on a `done`
close is the fix, an item on a `duplicate` or `superseded` close is its target, a test is the
proof. A `duplicate` or `superseded` close needs no target (a note can still say why), and a target
no longer has to be written into the note, `about` and `related` as well.

- ★ **An item must exist, and the closer must be able to read it, or the close is refused** and
  nothing is written. That is decided for every reason, not only `duplicate` and `superseded`. It is
  named as a link's object is: `#12`, `12`, `key:{key}`, its IRI, an alias's IRI, or `acme#12`, and
  stored as the item's IRI. An item is not evidence of its own close. In another ledger it is
  #2829's rule: `urn:cap:ledger:link-in:{ledger}` and that graph's read grant, with the grant
  checked before the lookup, so a caller without it learns nothing and `write` there does not stand
  in. There is no mirror: nothing in that ledger reads a close here, and nothing is written there.
- ★ **Any other IRI is stored as given and never fetched**, under no grant beyond the close. That
  includes the short alias spelling `gh:acme/web#12`, which cannot be told from a foreign IRI
  without reading the aliases graph. An alias's own IRI resolves.
- ★ **A close of an item already closed loses nothing.** It records no second close (0.14.1), so
  its evidence joins the close that stands, and that event's reason follows the verdict, decided in
  the update: closes that race record one event holding all their evidence, and each loser says
  `closed #1 done (1 evidence); it was already closed, so the verdict changed and this evidence
  joined that close`. After a reopen, the earlier close is no longer the one that stands. A close
  recorded with no status event (written before they existed, or by a raw store write) has nothing
  to hold evidence, so that is refused, with the remedy: reopen it and close it again.
- **A reopen keeps each close's evidence on that close's event**, and a second close starts its own.
- **Evidence is history, not an edge.** Deleting the item it names leaves the close and the IRI,
  including when that delete lands while the close is in flight, as `editTarget` does (a delete and
  a close in two ledgers cannot be one update). Deleting the closed item takes its events with it.
- **An import principal sends `closed-at=` and `evidence=` together**: the dated event holds both.
- **A close written before 0.18.0 holds no reason and no evidence** on its event, and its history
  line says only `closed`.

`…:item:{id}:history` shows each close's verdict and evidence, plain and JSON (`reason`, `evidence`),
by IRI and looking up nothing. The close's JSON answer adds `evidence` (the IRIs stored) and `targets`
(the items a `duplicate` or `superseded` close names). A close with no evidence answers as it always
did: `closed #12 (done)`.

```sparql
# Fixes that did not hold: closes whose evidence commit was followed by a reopen
PREFIX ledger: <https://ikigai-rs.dev/ns/ledger#>
PREFIX dcterms: <http://purl.org/dc/terms/>
SELECT DISTINCT ?item ?commit ?closed ?reopened WHERE {
  GRAPH <urn:iki:ledger:graph:default> {
    ?close a ledger:StatusEvent ; ledger:onItem ?item ; ledger:status ledger:closed ;
           ledger:closedReason ledger:done ; ledger:evidence ?commit ;
           ledger:eventSequence ?closing ; dcterms:created ?closed .
    FILTER(CONTAINS(STR(?commit), "/commit/"))
    ?reopen a ledger:StatusEvent ; ledger:onItem ?item ; ledger:status ledger:open ;
            ledger:eventSequence ?reopening ; dcterms:created ?reopened .
    FILTER(?reopening > ?closing)
    # The first reopen after that close, not every one since.
    FILTER NOT EXISTS {
      ?earlier a ledger:StatusEvent ; ledger:onItem ?item ; ledger:status ledger:open ;
               ledger:eventSequence ?between .
      FILTER(?between > ?closing && ?between < ?reopening)
    }
  }
} ORDER BY ?reopened
```

`eventSequence` and not the dates, because an importer's close carries its source date. What counts
as a commit is the query's to say; this one reads GitHub's `/commit/` from the IRI.

### Write shapes: a SHACL shape that refuses or warns on a write

A host can have a write checked against a SHACL shape before it lands (ledger #3724). **Off by
default**: a ledger with no shapes configured writes exactly as before and issues nothing more.

```rust,ignore
use ikigai_ledger::{ShapeOutcome, SpaceConfig, WriteKind};
let config = SpaceConfig::default()
    .write_shape("default", "urn:acme:shape:close-carries-evidence",
                 &[WriteKind::Close], ShapeOutcome::Refuse);
```

- **The shape is a resource**, read through the kernel when the write is made, and the write's
  would-be graph is validated at `urn:shacl:validate` in the same request, so bind
  `ikigai-shacl` (or another implementation of it) in the same kernel.
- **The would-be graph** is what the write would add, in the ledger's own vocabulary: a close is
  a `ledger:StatusEvent` with `ledger:onItem`, `ledger:status ledger:closed`,
  `ledger:closedReason` and each `ledger:evidence`; a comment is a `ledger:Comment` with
  `ledger:onItem` and `ledger:body`. A hand-back (`handback=true`) is checked as both `report`
  and `comment`. "A close carries evidence" is `sh:minCount 1` on `ledger:evidence`.
- **Refuse**: the write is refused (`Conflict`), naming the shape and each violated constraint
  in words (`MinCount on evidence: a close carries evidence`), and nothing is written.
- **Warn**: the write lands, and the firing is recorded on the request's trace span as the note
  `ledger-shape-warning`, naming the shape and the constraint; the tracer writes it as an
  ikigai-log line.
- ⚠ **A shape that fails to load refuses nothing**: an unreadable shape, or no validator bound,
  lets the write through and records `ledger-shape-unloaded` on the trace, naming the shape and
  the error.
- ⚠ **Only `report`, `close` and `comment` can be governed today.** `claim` and `label` are
  not checked yet, so a shape that lists either one is refused when the manifest is built (a
  panic in `write_shape`), rather than looking enforced and doing nothing.

`tests/write_shapes.rs` holds all of this.

### Explicit one-time backfill of `handedBackBy` (never at startup)

A hand-back written before 0.15.0 names no holder in the graph, but gonk's worker loop wrote it
as ``gonk worker `X` handed this back``. `ikigai_ledger::attribution::handed_back_by_backfill`
returns two SPARQL texts over one ledger's graph: a `SELECT` counting what it would recover, and
the `INSERT` that copies `X` into `ledger:handedBackBy`. Run the first through
`urn:iki:store:select` and the second through `urn:iki:store:update`, once, by hand. A comment
that does not name its worker that way is left alone, and a second run recovers nothing.

`tests/attribution_events.rs` has one test per event and per path.

## The doctor: everything wrong, at once, and nothing repaired

```text
$ source urn:iki:ledger:doctor
doctor: default (lifecycle kata-flight): 2 problem(s)

  orphaned       #3 is held by kata-ship/0abc (a machine claim) in `filed`, which is not in flight
                 remedy: release it (`delete urn:iki:ledger:claim item=3`), or move it into flight …

  lease-expired  #7's lease for kata-ship/9fff expired at 2026-10-09T15:30:00.000Z
                 remedy: take it over (`sink urn:iki:ledger:claim item=7 takeover=true from=kata-ship/9fff`), …
```

Eight checks, each a **stored SPARQL query** (`src/doctor/*.rq`) over the ledger's graph, with the
ledger's lifecycle filled in as terms:

| check | what it finds |
| --- | --- |
| `orphaned` | a machine's or an agent's claim (or one with no recorded kind) on an item whose state is not in flight; the detail names the kind |
| `abandoned` | an item in an in-flight state that nobody holds and that is not awaiting its dispatcher (a hand-back is waiting, not abandoned) |
| `lease-expired` | a claim whose lease ran out, judged on the kernel's clock; not while its holder's question waits for a person (since 0.28.2) |
| `unknown-state` | a `ledger:state` the ledger's lifecycle does not declare (a hand edit, an import, a ledger whose lifecycle changed) |
| `two-states` | an item holding more than one state, which only a raw store write can produce |
| `priority-duplicate` | an item holding more than one priority, which only a raw store write can produce; it ranks by the most urgent, and setting the priority again keeps one |
| `awaiting-closed` | a closed item still marked `ledger:awaiting` (since 0.8.0): a close clears a hand-back, so only a raw store write leaves one |
| `awaiting-stale` | an open hand-back waiting strictly longer than `awaiting-age` (default `24h`, since 0.13.1); names its wait and asks the dispatcher to check the evidence, then close or reject |
| `question-stale` | a question waiting for an answer strictly longer than `question-age` (default `24h`, since 0.28.2), by the question's own age; names the note that answers it |

`source urn:iki:ledger:doctor awaiting-age=3d` changes the hand-back threshold, and
`question-age=` the one for questions. Each accepts
positive durations (`30m`, `24h`, `3d`, `PT24H`) up to 366 days, like `lease=`. The age
comes from `ledger:awaitingAt`, written with the hand-back; ordinary worker comments,
claim releases and other item edits do not reset it. A new hand-back does. A keyed replay
does not. The cache expires when a wait crosses the threshold even with no intervening write.

For older awaiting markers without a timestamp, the newest comment's time is a conservative
lower bound. For an unmarked item, a newest comment beginning `Evidence:` (the old worker
convention) is a possible hand-back. These findings explicitly say **inferred**: historical
comments record text and an optional author, not the caller's dispatcher grants, so the
ledger cannot establish the author's role or recover an unrecorded hand-back flag. A later
comment suppresses this unmarked fallback. New dispatcher comments, rejections, closes and
reopens record an `awaitingAt` decision even when clearing the state, preventing earlier
legacy evidence from resurfacing. The doctor reports candidates for human review and never
sets an awaiting marker itself.

It is a read under the ledger's read grant, it reports every problem in one answer with a
remedy for each, and it **never repairs**: what to do about an orphan is a judgment, and a
detector that acts on its own findings is a reaper with a confidence problem. `as=application/json`
is the machine face. A `closed` item is checked like any other: a closed item still held, or
still in flight, is exactly the kind of leftover the doctor exists to show.

### Assertions: ask whether a step happened

```text
$ exists urn:iki:ledger:item:12:state:resolving
true
$ exists urn:iki:ledger:item:12:holder:urn:agents:session:4f2a
true
$ exists urn:iki:ledger:item:12:closed
false
```

A loop that has just claimed, moved or closed an item asks `exists` on the NAME of what should
now be true, and stops on `false` — so a skipped step is a failed check rather than a narrated
success. `holder:none` asks whether it is unclaimed and `holder:any` whether anyone holds it
(the `holder=` filter's keywords). An assertion about an item that does not exist is `false`; a
state name the ledger's lifecycle does not declare is **refused**, so a typo cannot read as "not
in that state". Each is a cacheable read under the store's write threads, so an unchanged
ledger answers from cache and **a write to the item invalidates it** (pinned).

⚠ **An item part takes a number or an opaque id, never `key:{key}`.** A key may contain `:`, so
`item:key:a:state` could be the state of the item keyed `a` or the item keyed `a:state` — and
the second is what `item:{id}` has answered since 0.4.0, so it keeps it. Reach a keyed item's
parts through its number or its IRI (`{iri}:state` works, since the IRI's id is opaque).

## Levels: different types, shared plumbing

Every item asserts `ledger:Item`, and may **also** assert a more specific class for its
level — a decision record, a review finding, a state transition — passed as `kind=` on
append and filtered with `kind=` on `items` and `next`. Different granularity really is a
different shape, so levels are different *classes*; what they share is the plumbing: one
identity scheme, five verbs, one manifold, one capability model, one set of threads, one
query surface, one selection surface.

Asserting the base class on every item is what makes that cheap in both directions —
"everything in the ledger" stays one triple pattern and needs no reasoner, and a new level
is additive: a class IRI and a shape. Nothing in this crate enumerates the subclasses.

⚠ A **level** is not a **ledger** and neither is a **layer**. Three axes, and collapsing
any two would be a mistake:

| axis | what it separates | mechanism |
| --- | --- | --- |
| **level** | granularity — a decision vs an issue vs a finding | an RDF class and its shape |
| **ledger** | partition and authority — a project, a client | a named graph and a capability |
| **layer** | participant — a person, a reviewer, an agent, a peer host | a named graph and a capability |

Ledger and layer are the *same mechanism on different axes*, which is a unification and
not a conflation: this crate builds nothing called a layer, but the primitive one would
need is here and has been driven by a concrete need rather than a design note. A graph that
is trying to be both is a graph nobody can reason about, so a host that adds the other axis
gives it its own graphs rather than overloading these.

## What is enforced, and where

`urn:cap:ledger:{read,write,delete,purge}:{ledger}` gate this module — **one grant per
ledger, matched exactly**. Delete and purge are separated from the everyday write grant
because they take work *out* of the record, and a ledger holds whatever anyone filed, so an
unrestricted read is not free either.

**Since 0.7.0 three verbs also have grants of their own** (ledger #1178, #1143), so that a
worker can be handed the work without the verdict on it:

| grant | reaches | and nothing else |
| --- | --- | --- |
| `urn:cap:ledger:claim:{ledger}` | `claim` Sink (take, renew, take over) and Delete (release) | |
| `urn:cap:ledger:comment:{ledger}` | `comment` and `decision`, keyed or not | |
| `urn:cap:ledger:close:{ledger}` | `close` and `reopen` | |
| `urn:cap:ledger:about:{ledger}` (0.10.0) | `item:{id}:about` Sink (add) and Delete (remove) | not the item Sink's own `about=`, which is the edit door |
| `urn:cap:ledger:alias:{ledger}` (0.15.0) | giving one of this ledger's items an alias, in a scheme the caller owns | see "Aliases" |
| `urn:cap:ledger:session:{ledger}` (0.22.0) | `item:{id}:sessions` Sink: recording an agent session's summary on the item's newest hand-back | see "Agent sessions"; in the worker grant, with the session graph's store read and write grants since ledger #3661 |
| `urn:cap:ledger:summaries:{ledger}` (0.22.0) | `…:{ledger}:sessions` Source: reading every session summary in the ledger | a READ grant, covered by `read:{ledger}` rather than `write`; no item, title or comment; outside the `session:*` family; see "Agent sessions" |
| `urn:cap:ledger:link-in:{ledger}` (0.17.0) | linking an item of ANOTHER ledger to one of this ledger's items, and unlinking it | **not** covered by `write:{ledger}`; see "Links across ledgers" |
| `urn:cap:ledger:write:{ledger}` | **all four of the above**, and filing, linking, labeling, deferring, editing, `about=` on the item, state | unchanged: no grant issued before 0.7.0 or 0.10.0 changed meaning |

A claim's or a close's note, and the release record a close writes, are part of that verb and
need no comment grant.

**Since 0.10.0 `about` has one too** (ledger #1315): a process that records where work went (a
layer mirror noting the offer it published, a hook noting the session that delivered) can add
and remove an item's `about` edges without the close grant that `write:{ledger}` carries. ⚠
**The worker grant below does not include it**: an `about` edge is what `items about=` finds
items by, so whoever issues grants decides who may add one, and adds the line
`urn:cap:ledger:about:acme` for that caller. `tests/about_grant.rs` holds it to its row: it adds
and removes, it is refused at close, comment, claim, label, edit, append and at another ledger,
and `write:{ledger}` still does both.

★ **The worker grant**, as an operator's config line (here for ledger `acme`): claim, renew,
release, comment, record its session's summary (0.22.0) and read, and **no close, no relabel,
no edit, no filing, no `about`**:

```text
urn:cap:ledger:read:acme
urn:cap:ledger:claim:acme
urn:cap:ledger:comment:acme
urn:cap:ledger:session:acme
urn:cap:store:read:graph:urn:iki:ledger:graph:acme
urn:cap:store:write:graph:urn:iki:ledger:graph:acme
urn:cap:store:read:graph:urn:iki:ledger:graph:acme:session
urn:cap:store:write:graph:urn:iki:ledger:graph:acme:session
```

⚠ **The last two lines are new with ledger #3661**: a worker records its session's summary into
the ledger's session graph, `urn:iki:ledger:graph:acme:session`. A worker holding the grant as
published in 0.22.0, without them, keeps claiming, commenting and handing back as before, and its
summary is refused by name: `Denied`, naming both missing tokens and saying that a worker grant
written before ledger #3661 lacks them, with nothing written. Nothing is written to the ledger
graph in its place, so a summary is never where the summaries grant cannot read it. Add the two
lines to every worker grant when deploying this version; until then a worker's summaries are lost
and its hand-backs are not.

The dispatcher who checks the evidence and closes adds `urn:cap:ledger:close:acme` (or holds
`write:acme`). The worker hands an item back with `comment handback=true` under its comment
grant, and the close grant is also what makes the dispatcher's own comment answer a hand-back
(see "Handing back"). When the host's door mints a principal for each worker, a worker's claim
is its own: another worker holding the same lines cannot release it (see "Claims"). `tests/worker_grant.rs` runs exactly the worker lines above: claim, renew,
comment and release succeed; close, reopen, label, edit, append, defer and delete are each a
typed `Denied` naming the grant that would do. `tests/session_summary.rs` runs the same lines
with the session line: a hand-back and its session summary succeed, and `about` is `Denied`.

★ **Routing a filed item to another worker is a label edit** (ledger #1234). A worker reads
`next labels=worker:<name>`, so the dispatcher moves an item by removing one label and adding
the other, under `write:{ledger}`:

```text
$ delete urn:iki:ledger:acme:label item=12 worker:lawnboy
unlabeled acme#12 worker:lawnboy
$ sink urn:iki:ledger:acme:label item=12 worker:bug
labeled acme#12 worker:bug
```

Delete accepts the label as piped text or `content`, and refuses `label=` by name
(`InvalidArgument`); a trailing `label=worker:lawnboy` is not treated as a label value.
Removing a label the item does not hold answers `NotFound`, for example
`acme#12 has no label worker:lawnboy`, without changing the item or its history.
The `unlabeled` success line is printed only when the label was removed.

Remove first, so the item is never offered to two workers. Each write stamps `modified`, and
`next`, `count`, `items` and the item see it on the very next read, cached or not
(`tests/label_edit.rs`). The worker grant can do neither half, so a worker cannot route work to
itself. A second dispatcher racing to remove the same label gets `NotFound` and must stop
before adding its destination label. This is still two writes: an interruption between them
leaves the item unrouted. For an atomic lifecycle transition, use the single-valued
compare-and-set `state` resource.

⚠ **What `claim`, `comment`, `close` and `reopen` DECLARE is `urn:cap:ledger:*`**, "holds some
ledger grant", not their own family. They must admit both their own grant and `write:{ledger}`,
and `ikigai-core` ANDs every `requires` and matches a family only as a trailing-`*` prefix, so
the one family both satisfy is the common prefix. The exact either-or is enforced in the
endpoint, and a refusal names both tokens. The cost is an over-offer: a caller holding only a
read or delete grant (and a store graph write grant) sees those four actions in its manifold and
is refused on invoking them. Declared stays a superset of enforced, never the reverse. A core
`requires` that takes one of several scopes would let each declare exactly its own two.

An action declares the **family** (`urn:cap:ledger:write:*`, "holds some ledger write
grant") and enforces the exact scope for the ledger the IRI named. The two halves are the
same scope; only the exactness differs, and the split exists because the kernel's
capability pre-check runs before an endpoint can read the ledger out of its own target.
`ikigai-store`'s per-graph write door is shaped identically.

⚠ The name goes **last** in the token — `urn:cap:ledger:read:acme`, never
`urn:cap:ledger:acme:read` — because `ikigai-core` matches a wildcard only as a trailing
`*`. There is no infix form, so a parameter that is not last cannot be declared as a family
at all.

### The store scopes: every door this crate goes through names one graph

A sub-request carries the *caller's* capability unchanged — `Invocation::issue` has no
attenuating or elevating form — so whatever this crate asks the store for, the caller must
hold. That used to mean `urn:cap:store:read` (the whole dataset) and `urn:cap:store:write`
(`DROP ALL`), which made "may file an item" and "holds the keys to the store" the same
grant, and let anyone holding the read grant query another ledger's graph directly, going
around every capability checked here.

**`ikigai-store` 0.2.2 closed both halves and this crate takes them.** Nothing here
resolves `urn:iki:store:select` or `urn:iki:store:update`; every read is
`urn:iki:store:graph-select` and every write is `urn:iki:store:graph-update`, each naming
one graph, each under a grant that names that same graph. So the grants an operator issues
are these — **per ledger, and a grant for `acme` is worth nothing at `bosatsu`**:

| to do this in ledger `L` | grant at this module | …and at the store |
| --- | --- | --- |
| read (`items`, `count`, `counts`, `item`, `next`, `ledgers`) | `urn:cap:ledger:read:L` | `urn:cap:store:read:graph:urn:iki:ledger:graph:L` |
| write (`append`, `backfill-closed-at`, `comment`, `close`, `reopen`, `claim`, `defer`, `link`, `label`, editing an item) | `urn:cap:ledger:write:L` | the read grant above **and** `urn:cap:store:write:graph:urn:iki:ledger:graph:L` |
| claim, comment, or close and reopen, alone | `urn:cap:ledger:claim:L`, `…:comment:L` or `…:close:L` | the same two as write |
| read the ledger's session summaries, alone (`sessions`) | `urn:cap:ledger:summaries:L` | `urn:cap:store:read:graph:urn:iki:ledger:graph:L:session` and **not** the ledger graph's read grant |
| read an item's or the ledger's sessions under `read:L` | `urn:cap:ledger:read:L` | the read grant above **and** `urn:cap:store:read:graph:urn:iki:ledger:graph:L:session` |
| record a session summary (`item:{id}:sessions`) | `urn:cap:ledger:session:L` | the read and write grants above **and** the session graph's: `urn:cap:store:read:graph:urn:iki:ledger:graph:L:session`, `urn:cap:store:write:graph:urn:iki:ledger:graph:L:session` |
| move 0.22.0's summaries (`sessions` Sink) | `urn:cap:ledger:write:L` | the ledger graph's read and write grants and the session graph's |
| delete (`Delete` on an item) | `urn:cap:ledger:delete:L` | the ledger graph's read and write grants, the session graph's read and write grants (ledger #3661) **and** `urn:cap:store:write:graph:urn:iki:ledger:graph:L:deleted` |
| purge | `urn:cap:ledger:purge:L` | the same five as delete **and** `urn:cap:store:read:graph:urn:iki:ledger:graph:L:deleted` |

⚠ **Delete and purge need a write grant for TWO graphs**, because the graveyard is a
second graph and a scoped write cannot reach across. That is the one line of this table an
operator will get wrong, which is why it is a row and not a footnote. ⚠ **And purge needs the
graveyard's READ grant as well** (0.3): it looks there for what an earlier delete archived,
and the store refuses a `DELETE … WHERE` over a graph without the read grant for it. Without
it, purge refuses before touching anything and names the token.

★ **The summaries grant is narrow at the store too** (ledger #3661). A sub-request carries the
caller's capability unchanged, so whoever reads the set also holds the store grant for the graph
the set is in, and can resolve the store's own doors with it. Until ledger #3661 that was the
ledger graph's read grant, which reads every title; now the summaries are in
`urn:iki:ledger:graph:L:session`, which holds nothing else, and that graph's read grant is the
only store line the summaries grant needs. Every other narrow grant here still works the old way
(a worker's claim grant sits beside the ledger graph's write grant), because claiming and
commenting really do read and write the item.

⚠ **Delete and purge need the session graph's read and write grants too**, since ledger #3661:
a delete moves the item's summaries from that graph to the graveyard, and a purge destroys them.
Without them either is refused by name before anything moves.

⚠ **The two halves are separate grants and neither implies the other.**
`urn:cap:ledger:read:acme` without the store's graph-read token is a ledger you may address
and cannot read, and `urn:iki:ledger:ledgers` **refuses** rather than leaving it out — a
ledger missing from the inventory is indistinguishable from one with nothing filed in it, and
the refusal names the exact token to add. That is a host misconfiguration with a mechanical
fix, and it is the one this table exists to prevent.

Each action **declares** the family (`urn:cap:store:read:graph:*` — "holds some grant under
this prefix") and the store **enforces** the exact graph, because the kernel's capability
pre-check runs before an endpoint can read the ledger out of its own target. The same split
the ledger's own grants use, for the same reason.

⚠ **A family HELD is not a grant.** A capability that carries the literal
`urn:cap:ledger:read:*` or `urn:cap:store:read:graph:*` (a script host's marker, say) names no
ledger and no graph, so every read here refuses it: the kernel's floor when the store family is
missing, the exact per-ledger check when it is not. A caller needs the exact tokens of the read
row above, and those satisfy every read, `next` included. `tests/read_grants.rs` pins both
(ledger #1220, where a root-run script on gonk carried only the ledger marker and read the
refusal as `next` over-declaring).

### What this closes, and the one thing it does not

⚠ **First, the direction that is easy to forget: the table above has to be ENOUGH.** A
boundary is two claims — these grants reach no further, *and* these grants reach this far —
and only the first of them is interesting to write a test for, which is why 0.2.0 shipped
with the second one holed. `item:{id}`'s `Source` and `Exists` went on declaring the broad
`urn:cap:store:read`, so a caller holding exactly this table could list a ledger and file
into it and was **denied reading a single item out of it**; the only workaround was the
whole-dataset grant this section exists to stop needing. Nothing caught it because every
`item:{id}` read in the suite ran under root, where a broad token is held by definition —
the boundary was tested everywhere except the action that broke it. Fixed in 0.2.1, and
`tests/grants.rs` is now the shape that keeps it fixed: it reads **every** `(resource,
verb)` pair off the bound space itself, refuses to pass if any of them is unexercised, and
runs all of them against a live ledger under exactly this table and nothing more.

**And the direction that is easy to remember: a caller holding only the grants above cannot
reach another ledger by any route this crate offers or composes over.** Eight doors are
tried in
`tests/ledgers.rs::a_caller_granted_one_ledger_cannot_reach_another_by_any_route` — this
module's listing, ready set and append at the other ledger, the store's two broad doors,
and the store's narrow doors aimed at the other ledger's graph and at its graveyard — and
all eight are refused. Until 0.2.0 that file carried the opposite test, asserting the leak
and telling whoever made it fail to come and fix this paragraph.

⚠ **A host that hands a ledger caller `urn:cap:store:read` anyway has given it every graph
in the store**, and the store is right to answer: that grant means the whole dataset and
always did. The change is *what kind of fact that is*. It was a *substrate hole* — the
narrow grant did not exist, so the broad one was the only way to run a ledger at all. It is
now a *host-configuration decision*: nothing this crate declares asks for the broad grant
(**since 0.2.1**, and `tests/grants.rs::no_action_declares_a_scope_outside_the_published_grant_list`
is what makes that sentence checkable rather than merely written down), a host reading the
manifold sees only the per-graph families, and issuing the broad one is a choice with no
reason behind it. `a_host_that_hands_out_the_broad_store_grant_still_has_a_bypass` pins the
other half in `tests/ledgers.rs`, because the two facts are only useful together.

⚠ **And the per-verb grants are a boundary only where the store's door is closed to the
caller.** A worker holds `urn:cap:store:write:graph:urn:iki:ledger:graph:L` because every ledger
write goes to the store under the CALLER's capability; in a kernel where it can also resolve
`urn:iki:store:graph-update` directly, that token is raw quad authority, and one SPARQL update
closes an item without the close grant.
`tests/worker_grant.rs::the_store_token_a_worker_holds_is_still_raw_authority_without_a_door_rule`
pins it on a bare kernel. This crate cannot close it (a sub-request has no elevating form), and
a host's door can: gonk's refuses a raw `graph-update` against a ledger graph unless the
capability carries an explicit raw grant for it (ledger #878), so behind gonk's doors the worker
grant is what it says.

Two consequences worth stating plainly:

- **This is a tenancy boundary now**, where before it was a set of doors on one side of an
  open room. An agent's grants really are the set of ledgers it can touch — through this
  module and through the store underneath it.
- **It is not a boundary against the host itself.** Whoever configures the kernel chooses
  what every caller holds, and a host that binds the store's broad doors on a served
  transport has made a different decision about a different resource. That is the store's
  surface to reason about, not this one's.

### SPARQL never leaves the process: `SERVICE` and `LOAD` are refused

⚠ **The table above is also a grant to evaluate SPARQL**, and that was a network hole until
`ikigai-store` 0.2.10 (ledger #1085, #1083). A caller holding exactly this table can resolve
`urn:iki:store:graph-select`, `graph-ask` and `graph-update` on its own ledger's graph
directly, not only through this module. In any host where `oxigraph/http-client` is unified
on (`ikigai-cli` has it, through rudof), oxigraph installs an HTTP handler on every evaluator
that does not refuse one, so a `SERVICE <http://…>` sent there, or a `LOAD <url> INTO GRAPH`,
was an outbound request with no `urn:cap:net:*` anywhere near it. Reproduced against 0.2.9:
three `POST`s from the read doors and a `POST` plus two `GET`s from the update door, to a
local stub, under these grants and nothing else.

This crate itself never evaluates SPARQL (no `SparqlEvaluator`, no oxigraph dependency) and
never puts caller text into a query except as a term the store builds, so no ledger input can
spell a `SERVICE`. The fix is the store's, and this crate's part is its **floor, 0.2.10**, so
a host composing this ledger cannot resolve a store that still fetches.
`tests/service_egress.rs` holds both halves under the published grants: the store doors
refuse `SERVICE` and `LOAD` as a typed `InvalidArgument` and nothing reaches the stub, and
ledger content that spells them is stored and read back as text. Run it with
`--features http-client` (CI does) to build the crate the way those hosts are built; its
control, cfg'd on that feature, shows raw oxigraph really fetching in that build.

## The vocabulary

`https://ikigai-rs.dev/ns/ledger#`, self-contained in `src/vocabulary.ttl` (the `sig:` and
`log:` precedent). The public `/ns/ledger` copy is deployed by hand from this file after
releases that change the vocabulary. Its version is independent of the crate version. Reused where a term
already exists: `dcterms:title` / `created` / `modified`, `prov:Entity` / `Activity` /
`generatedAtTime` / `invalidatedAtTime`, and `sig:contentHash` for the tombstone digest —
the same predicate `ikigai-sign` and `ikigai-log` write, so the three join in a query
instead of colliding.

⚠ One term probably does not belong here: **`ledger:about`**. `ikigai-browse` already has the
same edge under another name (`ik:annotates`, in the kernel's vocabulary), so today
"everything filed against this file" is a union of two predicates that mean the same thing.
The right fix is a general `ik:about` in `ikigai-vocab` with both as sub-properties. That is
a core change, so it is reported rather than reached; migrating is one SPARQL UPDATE over
one graph.

## Not built, on purpose

- **No HTML face.** Items serve `text/plain`, `text/turtle` and `application/json`. A rendered face belongs with
  the rest of the browse stack, which dispatches XSLT on `rdf:type`; nothing here forecloses
  it.
- **No event graph.** kata records every mutation as an event row. Here the mutation history
  is the kernel's to tell — `ikigai-log`'s tracer already writes resolutions, cache hits and
  capability denials — and duplicating it in the domain graph would be two records to
  disagree. ⚠ The exception is attribution (since 0.15.0, ledger #2819): who claimed,
  released, handed back and edited an item is a domain fact a work query asks for ("what did
  this agent do"), so those events are in the ledger's graph. They record who and when, never
  a before and after. An import principal can record such events after the fact (ledger #2843),
  marked as imported.
- **No reaper.** A lease that runs out is reported (by `next`, the doctor and `stalled`),
  recorded by the dispatcher's sweep (`lapse`), and taken over by an explicit act; nothing
  releases or reassigns a claim on its own, because "owned" has to mean something a reader can
  check.
- **No key on an existing item.** A key is given at filing and never changed, so an item
  filed before keys existed cannot gain one through a resource here — that is one SPARQL
  UPDATE over the graph, and a migration's job rather than an endpoint's.
- **No comment editing.** Comments are append-only by design.
- **No dispatch note yet.** A dispatcher can only `comment` on a claimed item, and a worker
  cannot tell that comment from anyone else's (`tests/dispatch_note_gap.rs`). The proposed
  design, a note addressed to the current claim's holder and epoch, is in
  [docs/dispatch-notes.md](docs/dispatch-notes.md) (ledger #3710).
- **No `deferred-until` date.** Readiness that turns on the wall clock would go stale in the
  cache with no golden thread to cut it, so resuming is an act rather than the passage of
  time.

## Accessibility

The ledger's default face is plain text people read in a terminal: item lines, `next`, write
answers, the doctor and every refusal. [ACCESSIBILITY.md](ACCESSIBILITY.md) says what that text
is, the rules it follows, what is not tested, and how to report a barrier.

## Status

All thirty resources are bound, tested, and walked clean by `ikigai-conformance`
(`AUTHORITY` included — every mutating action declares the scope it enforces). So are the two
alias resources of `alias::space()` (`tests/alias_conformance.rs`).

**A host must bind this crate's space for the resources to resolve.** It composes with
`ikigai-store`'s space — store first, ledger second, behind a `Fallback` — and the store's
`DurableStore::open` is what names the dataset on disk. See "Composition" above.

### 0.26.0: decision records, claimed dates held to their item, and exact counts for racing imports

#### Decision records (ikigai-ledger PR 137)

`urn:iki:ledger:{ledger}:decision` records a decision as a typed comment: the filer asserts who decided
(`decided-by=`, an actor IRI that may name a collective) and when (`decided-at=`, with an explicit zone), and the
record carries both `ledger:Comment` and `ledger:Decision`. The vocabulary adds `ledger:Decision`,
`ledger:decidedBy`, `ledger:decidedAt` and a closed `ledger:DecisionShape`; it is now versioned independently
of the crate (0.26.0 here). It takes the comment grant. See "Decision comments" above. Redeploy /ns/ledger.

#### Claimed dates held to the item they date (ledger #4010)

Three claimed dates an import principal could send were accepted and
recorded wrong; each is now refused, with the reason and what to send instead. Nothing a
caller without a claimed date writes changes.

- **A claimed `modified` without a claimed `created`** is refused. The filing is stamped now,
  so the item was recorded as changed before it was filed. Send the item's source `created`
  with it.
- **A comment's or a note's claimed `created` before the item was filed** is refused, as a
  link's, a state move's and a close's already were.
- **A claimed date with no zone, or with text after its offset**, is refused. A local time
  was read as UTC, and anything after an offset's `±HH:MM` was ignored. A claimed date names
  its zone: `Z` or `±HH:MM`.

#### Racing history imports (ledger #3984)

A history import reports how many of its own
events were recorded even when a concurrent re-send records some of the same source IDs
before its update. Both the plain and JSON answers count those events as already recorded.

### 0.25.0: core 0.4 (ledger #3937)

The public API now uses `ikigai-core` 0.4 types, so a consumer still on core 0.3 cannot mix
them. Core 0.4 makes a scope opaque and a denial structured; this crate builds its refusals
from the same messages as before, so every refusal reads the same. No behavior changes.
Normal and test dependencies share core 0.4: store 0.6.0, vocab 0.4.1, conformance 0.15.0
and shacl 0.7.0.

### 0.24.0: text search over bodies and comments, several words, and where each row matched

A minor release: four optional inputs and one new JSON field. A read that names none of them
gets the answer it got before, byte for byte.

- **`match=`, `search=`, `search_mode=` and `whole_word=` on `items`, `count` and `next`**
  (ledger #3803), single-ledger and `ledgers=`: `text=` and the new several-word `search=` look
  in the title (the default), the body and the comments, every word required unless
  `search_mode=any`, optionally at word boundaries. `text=` is now declared on `next` too.
  Each JSON row read with a search gains `matches`, `{field, excerpt}` per field that
  matched, which holds under `omit=`; the plain `items` face adds a `matched in` line for a
  body or comment hit. See "Searching bodies and comments, several words at once".

### 0.23.1: a list row can leave out bodies, comments and attribution

A patch release: two optional inputs and one new JSON field; no existing answer changes shape.

- **`omit=` and `comments=` on `items` and `next`** (ledger #3781, PR 128), single-ledger and `ledgers=`: `omit=` takes any
  of `body`, `comments`, `attribution`; `comments=` is `all` (the default), `last` or `none`. JSON schema 1 holds: an
  omitted body is `""`, omitted comments are `[]` (or the newest one under `last`), an omitted attribution is left out
  as an unattributed one is, and every row gains `omitted`, the sorted list of what it left out. `comments=none` runs
  no comments query at all; `last` runs a bounded one. The plain and Turtle faces refuse a shape that leaves anything
  out. See "Leaving bodies and comments out of a list row".

### 0.23.0: stalled claims, dispatch notes, write shapes, and session summaries in their own graph

A minor release. Two existing answers change: a label removal that removes nothing is refused, and the plain
face says priorities and groups in words. Summaries recorded by 0.22.0 move only by an explicit step.

- **Stalled claims** (ledger #3709, PR 120): `urn:iki:ledger:{ledger}:stalled` lists open items held on a lease
  that has run out, oldest first, each saying whether its lapse is recorded; `urn:iki:ledger:{ledger}:lapse`
  records each lapse once as a `ledger:LapseEvent` in the item's history and can route it to a person. Nothing is
  released or reaped. See "A lapsed lease is recorded once, listed, and can be routed to a person".
- **Dispatch notes** (ledger #3710, #3718, PR 121, 124): the dispatcher writes a `ledger:DispatchNote` to a
  claim's holder at its epoch, and the holder acknowledges it on the record. See "Dispatch notes".
- **Write shapes** (ledger #3724, PR 126): a host-configured SHACL shape refuses or warns on a claim, hand-back,
  comment or other write before it lands. See "Write shapes".
- **Session summaries in their own named graph** (ledger #3661, PR 118), with `ledger:sessionItemNumber`. ⚠ A
  worker recording summaries now needs the session graph's store read and write grants beside
  `urn:cap:ledger:session:{ledger}` (see the grant table); summaries 0.22.0 wrote move by the explicit `sessions`
  Sink, never at startup.
- **A label removal that changes nothing is refused** (PR 119) instead of answering success.
- **Plain faces say priorities and groups in words** (PR 125).
- **Waiting for a held item** is documented (ledger #3711, PR 123): wait on the store's change feed instead of
  retrying a refused claim. No endpoint is added.

After the release, `/ns/ledger` needs a redeploy (Brian's) so the published vocabulary carries 0.23.0 and the lapse
and dispatch-note terms.

### 0.22.0: agent session summaries, a summaries-only grant, and a fourth finding severity

A minor release: new resources and a new grant; no existing answer changes shape.

- **An agent session's summary on its hand-back** (ledger #3022, PR 111): a worker records a content-free
  summary of the session that did the work (model, tokens by category, time, turns; no cost) under
  `urn:cap:ledger:session:*`, read one item at a time at `…:item:{id}:sessions`. Delete and purge carry an
  item's summaries with it (PR 112).
- **A ledger's summaries as one set** (ledger #3647, PR 114): `urn:iki:ledger:{ledger}:sessions`, newest
  first, paged, raw, item ids only. A new grant `urn:cap:ledger:summaries:{ledger}` reads that set and is
  refused every item's title at this crate's doors; `read:{ledger}` also covers it. ⚠ The grant still needs
  the ledger graph's store read beside it, which reads the whole graph at the store; summaries in their own
  graph is ledger #3661. A ledger named `sessions` is now reserved.
- **The ledgers listing has a JSON face** (ledger #3654, PR 116): `urn:iki:ledger:ledgers as=application/json`
  answers schema 1, `{schema, ledgers: [{name, graph, open, total}]}`, with the same rows and permission checks as
  the plain and Turtle faces.
- **Findings have four severity levels** (ledger #3656, PR 115): `ledger:Finding` documents
  `severity:critical`, `severity:major`, `severity:minor`, `severity:trivial`, highest first. Review runners map
  critical = critical, high = major, medium = minor, low = trivial; existing labels keep their meaning, and the
  built-in `next` policies do not rank by severity.
- **Consistency fixes**: the items page and its total come from one store query (ledger #1741, PR 108); a
  listing's records and totals from one store snapshot (PR 109); a lifecycle field ambiguity and a cross-ledger
  delete race are fixed (PR 110).
- `ACCESSIBILITY.md` records each check as Pass, Fail or Blocked (PR 113).

After the release, `/ns/ledger` needs a redeploy (Brian's) so the published vocabulary carries 0.22.0, the session
summary terms and the fourth severity level. Finding docs in `ikigai-gonk-starter` that list severity levels need the
same update there.

### 0.21.2: contracts say which writes a retrying client may send again

A patch; no answer changes shape.

- **Resend declarations** (ledger #3382, on ikigai-core 0.3.4's `ActionSpec.resend`): `append` and `comment` declare a resend safe when it carries `key` (a replay answers `existing` and writes nothing); history imports declare it safe outright (every accepted event has a stable source id). Claims and untokened `from=` moves stay undeclared: a same-holder claim replay extends the lease, and `from=` is a precondition rather than a request identity (a state move takes `idempotency-key=` since ledger #4061). See "Resending writes after a lost answer".

### 0.21.1: daily counts stay cached across ledgers, on ikigai-store 0.5.0

A patch release; no answer's shape changes.

- **A write to one ledger no longer recomputes another ledger's daily counts** (ledger #2916): `counts`
  hangs on its own ledger's graph thread, which ikigai-store 0.5.0 provides (per-graph freshness,
  ledger #3322), instead of the thread every scoped write cuts.
- **ikigai-store 0.5.0**, which also binds `urn:iki:store:graph-written:{graph}`.

### 0.21.0: a label grammar enforced everywhere, and a ledger that stays fast and closable as it grows

A minor release, because one input that was accepted is now refused: a label outside the label
grammar. Everything else is a fix or a speedup, and no answer's shape changes.

- **The label grammar is enforced wherever a label is written** (ledger #2634), `append labels=`
  included: `label content="repo:x worker:y p2"` is refused instead of being stored as one label
  with spaces in it, and nothing is stored.
- **Close, reopen and backfill stay possible in a large ledger** (ledger #3256): their patterns are
  anchored on the item's own status events, so the store's scoped copy no longer grows with every
  closed item in the ledger. Before this, a ledger of about 62,500 closed items refused every close.
  A close or reopen that loses a race with another status write retries from a fresh read, and after
  eight tries is refused as Conflict, naming the item. See "What a close and a reopen cost".
- **Listings no longer scan the whole ledger** (ledger #3255): `items` runs the corpus check behind a
  one-query probe, so the ⚠ footer and JSON `unreadable` are unchanged while an ordinary listing skips
  the two full scans (about 3.9 s to 0.5 s at ten times today's size).
- **`next` loads only what readiness reads** (ledger #3257), and an unbounded load fills labels and
  links linearly (about 1.8 s to 0.85 s at ten times today's size).
- **Dated close and reopen history is marked as claimed** (PR 95), like dated filing already was.
- **A scale harness** (ledger #3241), `tests/scale_round.rs`, ignored by default: the listings, `next`,
  `append` and `close` at 1x, 10x and 100x of a realistic ledger.

### 0.20.0: listings across ledgers, by priority and sorted; the claim's fencing epoch

A minor release: new arguments and terms, all additive, so an existing caller is unaffected.

- **A listing across ledgers** (ledger #3190): `items` and `count` take `ledgers=alpha,beta`, the
  union of the named ledgers, each read under the caller's own grants; an unreadable ledger is
  omitted without being queried. See "A listing across ledgers" above.
- **Filtering by priority** (ledger #3203): `priority=0,1,none` and `without_priority=…` on
  `items` and `count`, single ledger or union, inside the shared query before paging. Values
  other than 0 to 4 and `none` are refused instead of being ignored.
- **Sorting** (ledger #3192): `items sort=` by `priority`, `created`, `modified`, `number` and
  `landing`, a topological order of the `blocks` links in which a blocker comes first; a cycle
  refuses the listing and names its items. The default stays `-modified`. See "Sorting a listing".
- **A claim's fencing epoch** (ledger #3205): every grant and takeover raises `ledger:claimEpoch`,
  a holder's write that names a stale `epoch=` is refused as Conflict, and `claim item=… epoch=…`
  answers whether an epoch is current. See "A claim carries a fencing epoch" above.
  **Vocabulary.** New: `claimEpoch`.
- **A reject names the hand-back it rejected** (ledger #3071), below.

#### A reject names the hand-back it rejected (ledger #3071)

The comment that takes an item off `awaiting` now records each hand-back it answered
(`ledger:rejects`), and its JSON carries them as `rejects`, so a reader can skip rejected evidence
after someone hands the item back again. Additive: a comment that rejected nothing has no such key,
and the plain face gains a `rejects:` line only on one that did. See "Handing back" above.
**Vocabulary.** New: `handBack`, `rejects`.

### 0.19.0: core 0.3 scoped content store (ledger #2965)

The public API now uses `ikigai-core` 0.3 types. Core scopes held content to its deliverer;
principal-less holds belong to root, and unscoped content-store writes are root-only.
Normal and test dependencies share core 0.3: store 0.4.0, vocab 0.3.0, and conformance 0.14.0.
This crate makes no direct content-store writes.

### 0.18.1: counts joins status history once (ledger #2969)

On supported older Oxigraph planners, the nested optional status-history query scanned history
again for each item. A signed-in reader could reach the store's five-second budget on a ledger
of about 3,000 items. Counts now projects that history in a subquery and joins it once, within
one store read. The date sweep, close/reopen semantics, backfill markers and grants are unchanged.

`tests/counts_at_scale.rs` builds a persistent 2,900-item ledger with 2,200 closes (1,781
backfilled), comments, imported and sequenced status events, claim/state/edit history and links
across ledgers. It disables caching, reads as a non-root capability at the store's default
five-second budget, checks the daily totals and Turtle backfill markers, and bounds each CSV
read to two seconds. It was also run locally on affected Oxigraph 0.5.11.
On a local debug build with 0.5.11, the original query refused at 5.143 seconds; the subquery
answered in 741–758 ms in the final compatibility run. These are synthetic-fixture measurements, not a live-ledger benchmark.

### 0.18.0: an edit event names what it changed (ledger #2841)

**What an edit changed (#2841).** A `ledger:EditEvent` now records its object in the update that
makes the change: the label, the states before and after, the link type and the other item, the
about target, the names of the fields and never their values. A write that changed nothing keeps
its event and names no object. New: the resource `…:item:{id}:history` (plain and JSON, under
`read:{ledger}`), `json::HistoryDocument`, and the terms `stateFrom`, `stateTo`, `editLabel`,
`editTarget`, `editLinkType` and `editField`. A delete leaves `editTarget` on other items' events.
See "What an edit changed, and an item's history" above. Redeploy `/ns/ledger` after this release:
it gains the six terms.

**Evidence on a close (#2842).** `close` takes `evidence=<iri>`, repeatable, recorded as
`ledger:evidence` on that close's status event, with `ledger:closedReason` beside it, in the same
update. A reopen keeps both there. An item as evidence must resolve or the close is refused (across
ledgers, `link-in`); any other IRI is stored as given and never fetched. A close with evidence
answers `closed #1 done (2 evidence)` or `closed #2 duplicate of #1`; JSON adds `evidence` and
`targets`. A close's history line now names its verdict (`closed done`), where #2841 said `closed`;
`json::HistoryEvent` gains `evidence`, and its `reason` holds a close's verdict too. See "Evidence on
a close". `ledger:closedReason` drops its `rdfs:domain`, and the vocabulary gains `ledger:evidence`:
redeploy `/ns/ledger` for those as well.

**`next drain=` and `next state=` (#2865).** `next` narrows to the open items whose current state
drains to a step, or is a state, after blocked items, cycles and leverage are computed over the
whole ledger, so the filtered ranking is the unfiltered one with the other items taken out. An
unknown name is refused with a sentence naming the lifecycle's drains or states. New:
`Lifecycle::drains` and `Lifecycles::drain_names`. See "Asking one step for its work". Without either
argument `next` answers as it did.

**An importer's history (#2843).** `…:{ledger}:history` takes one item's past claim, release, edit
and status events as Turtle from a `ledger:Importer`, marked `ledger:createdSource "import"`, under
the date rules of `closed-at=`, and a re-sent source id changes nothing. History only: the item, its
mirrors' versions, the status sequence and the daily counts do not move, and each history face says
imported. Anyone else is told to write the change itself. New: `ledger:eventKey` (redeploy
`/ns/ledger`), `json::HistoryEvent`'s `imported`, `source_id`, `author` and `committed`,
`json::Answer`'s `recorded` and `already_recorded`. ⚠ `history` is now a reserved ledger name, so a
ledger already called that can no longer be addressed. See "An importer's history", with its
measurements and the store limits it reaches.

**A lifecycle's legal moves (#2863).** A `ledger:LifecycleState` may list `ledger:movesTo`. When a
lifecycle declares any, the state Sink refuses a pair it does not declare with a `Conflict` naming
the lifecycle and every legal move from `from`, before anything is read or written, and the plain
lifecycle face names each state's moves. `Lifecycle::parse` refuses a move that is not between two of
its states. A lifecycle with none behaves as it did, and built-in `kata-flight` declares none. New:
`LifecycleState::moves_to`, `Lifecycle::declares_moves`, `Lifecycle::allows_move` and the term
`ledger:movesTo` (redeploy `/ns/ledger`). See "A lifecycle may declare its moves".

**A state event names the lifecycle's version (#2864).** Every transition's `ledger:EditEvent` records
`ledger:lifecycleVersion`, read from the document's `owl:versionInfo` or, if it has none, a
`ledger:lifecycleVersion` on the lifecycle, in the update that makes the move. The history shows it:
`state filed to queued  lifecycle version 1`, and an older event says it has none (`null` in JSON).
⚠ `Lifecycle::parse` now refuses a document with no version, so a host's own lifecycle needs one line
added on upgrade; built-in `kata-flight` is version `1`. New: `Lifecycle::version`,
`json::HistoryEvent`'s `lifecycle_version` and the term `ledger:lifecycleVersion` (redeploy
`/ns/ledger`). See "A state event names the lifecycle's version".

**Delete and purge in proportion to the item (#2922).** A delete and a purge name the item, or one of
its comments, events and links, in every pattern they send, so the store's scoped door copies the
item and nothing else: on a 996,147-quad ledger a delete takes 0.07 s and about 1 MiB at the default
bound, where 0.17.0 refused past 250,000 quads and, with the bound raised, took 4.0 s and 1.9 GiB.
The removal is not batched, and each update stays atomic. Since #2941 the dependents are one
`VALUES` list, which ikigai-store 0.3.3 narrows, so an item with any number of them goes the same
way (this release requires that store); only a blank-node dependent falls back to the old form,
inside the bound only, for a purge. A live purge also counts its "no unlisted dependent" check once
per update instead of once per quad: at 500 dependents that took 77 s in a debug build. See "What a
delete and a purge cost".

**A listing row is the item its own read shows (#2927).** The JSON and Turtle `items` faces now
carry an item's links into other ledgers and, in JSON, its `mirrored` edges, as `item:{id}` does;
until 0.18.0 a row held only the links within its ledger and no `mirrored`. They are read for the
whole page in two queries (links out, mirrors in), never one per item, with the same
`not readable under your grants` rule. At #2922's profile (3,690 items, 447,332 triples) a JSON
page of 50 took 0.017 s, against 0.019 s before, which is noise. The plain face is unchanged.

**A `next` row is that item too (#2931).** The JSON `next` face's items, ranked and excluded alike,
carry the same links across and `mirrored` edges, read for the whole selection in the same two
queries; until 0.18.0 they were rendered without them, so a `next` row and its item face disagreed
on any item with an edge across. The plain and Turtle `next` faces are unchanged.

**An importer's past keeps the source's `modified` (#2928).** A comment with `created=` or a close
with `closed-at=` from an import principal moves the item's `modified` only forward, to the later of
its current value and the claimed date, instead of stamping the kernel's time; undated writes, and
every write by anyone else, stamp the time as before. On 0.17.0 an importer that filed with the
source's `modified` and then replayed comments and a close ended every such item at the import time,
so `priority-recency` ranked imported open items as just updated. See "Which writes move
`modified`" under attribution.

**The rest of an importer's replay can be dated (#2939).** The label, defer, about and item-edit
Sinks, the Deletes beside the first three, the reopen Sink and the link's Delete (an unlink) take
`created=` from an import principal under the same rule as a link (one check,
`attribution::resolve_claimed`): the event carries the date, marked claimed (a reopen's status
event as a dated close's is), a note the write adds carries it too, and `modified` moves only
forward. Anyone else sending `created=` is refused with the link's sentence; on 0.17.0 the reopen
refused every `created=` and the others, an unlink included, ignored it, so an imported item
labeled, deferred, edited, reopened or unlinked after filing ended at the import. A dated link is
also no earlier than its TARGET's filing now, within a ledger and across ledgers (#2939); it was
held to the subject's only. ⚠ The cross-ledger **mirror** stays undated on purpose: it records
whether the subject is open and whether the edge is present at the moment it is written, for the
target's `next`, which is not a fact the source dated.

**A claimed `modified` after the filing's commit reads as claimed (#2932).** The read took a
claimed `modified` to hold only while it was earlier than the filing's `committedAt`, so a comment
or close an importer dated between that commit and now moved `modified` to the source's date, as
#2928 meant, and the faces then called it the kernel's. The filing and every dated write now record
the date they claimed in `ledger:claimedModified`, and the claim holds while `modified` still equals
it: an undated write still ends it. An item written before 0.18.0 has no `claimedModified` and is
read as before, which is right for it, since its only claim is the filing's.

**An importer dates a link and a state move (#2934).** The link Sink (within a ledger and across
ledgers) and the state Sink take `created=` from an import principal, under `closed-at=`'s date
rules: the edit event carries the date (and a link across ledgers its link node, a state move its
`since`), marked `ledger:createdSource "import"`, and the item's `modified` moves only forward to
it, per #2928. Anyone else sending `created=` is refused with the reason; without it both stamp the
time as before. Until this, a link or a move an importer replayed after filing stamped the kernel's
time, so an item linked or moved after filing ended at the import. ⚠ An imported (history-only) event is now told apart by `ledger:eventKey`, not
`ledger:createdSource`, since a dated link or move carries that mark and did change its item:
the mirror version and the status sequence count it, and the history face shows its lifecycle
version. On 0.17.0 the link Sink ignored a `created=` from anyone; it is now refused unless the
caller is an import principal.

### 0.17.0: typed links across ledgers (ledger #2829)

**Typed links across ledgers (#2829).** `blocks`, `parent` and `related` may point at an item of
another ledger, admitted by the new `urn:cap:ledger:link-in:{ledger}` on the target's ledger
beside `write` on the subject's. The edge is a `ledger:Link` in the subject's graph, and the ledger
keeps a `ledger:Mirror` in the target's (the subject's IRI and open bit only), versioned so that
no race leaves it stale. The target's `next` excludes an item with an open blocker elsewhere. New:
`CAP_LINK_IN`, `select::Excluded::BlockedAcross`, `model::Mirrored`, the JSON fields
`blocked_elsewhere` and `mirrored`, and the terms `Link`, `Mirror`, `linkType`, `linkTarget`,
`mirrorOf`, `subjectOpen`, `linkPresent` and `mirrorVersion`. See "Links across ledgers" above. Redeploy `/ns/ledger` after this release: it gains the eight terms.

### 0.16.0 (published 2026-11-01): aliases by scheme (ledger #2828)

An item can be named by an external id: a `(scheme, value)` alias such as `kata:<uid>` or
`gh:<owner>/<repo>#<n>`, unique per scheme across the deployment, resolved by every item reference
(`item=`, the item IRI, and the alias's own IRI `urn:iki:alias:scheme:{scheme}:value:{value}`). A
scheme is registered by one principal, its owner, and only the owner adds or removes its aliases; the
owner check and uniqueness are decided inside the write. Resolution never names an item to a caller who
cannot read its ledger. New: `alias::space()` (bind it beside `space()`), the grants
`urn:cap:alias:scheme:{scheme}` and `urn:cap:ledger:alias:{ledger}` (which `write:{ledger}` covers), and
the vocabulary terms `AliasScheme`, `Alias`, `schemeName`, `schemeOwner`, `aliasScheme`, `aliasValue`,
`aliasOf`. See "Aliases" above. Not a replacement for `key`.

### 0.15.0 (published 2026-11-01): who wrote it, and who worked on it (ledger #2827, #2819)

**A committer the door stamps, and a verified or claimed author (#2827).** Every item, comment
and tombstone records `ledger:committer` and `ledger:committedAt`; an author is verified (the
committer) or claimed (an enrolled delegate, or an import principal's foreign actor); an import
principal may claim authored dates. A principal can no longer send a free-text `author=`, and
every face tells verified from claimed. See "Who wrote it" above.

**Attribution events (#2819).** A first claim and a takeover write a `ledger:ClaimEvent`, every
release (by the holder, a dispatcher, a close or a takeover) a `ledger:ReleaseEvent`, every edit
that creates no node a `ledger:EditEvent`, and a hand-back names its holder
(`ledger:handedBackBy`); each event, and every status event, carries its committer. An import
principal may date a close (`closed-at=`). An explicit one-time backfill recovers
`handedBackBy` from legacy hand-backs. See "Who worked on it" above.

**Vocabulary.** New: `ClaimEvent`, `ReleaseEvent`, `EditEvent`, `takeoverFrom`,
`releaseReason`, `handedBackBy`, `editKind`. `claimedBy`, `claimedAt`, `claimKind` and
`claimPrincipal` lose `rdfs:domain ledger:Item`, because events carry them too. `closedAtSource`
may say `import`. The vocabulary now carries an `owl:Ontology` header whose `owl:versionInfo`
is the crate version (test-pinned), which devtools' `ns-drift` compares with the deployed
`/ns/ledger`: redeploy it after this release.

**Aliases by scheme (#2828).** An item may carry many `(scheme, value)` aliases, unique per
scheme across the deployment, and every item reference resolves one. A scheme is registered
with one owning principal, and only it adds aliases in it. New: `ikigai_ledger::alias` and its
space (`urn:iki:alias:scheme:{scheme}`, `…:value:{value}`), the `urn:cap:ledger:alias:{ledger}`
and `urn:cap:alias:scheme:{scheme}` grants, the deployment graph `urn:iki:alias:graph`, and the
terms `AliasScheme`, `Alias`, `schemeName`, `schemeOwner`, `aliasScheme`, `aliasValue` and
`aliasOf`. See "Aliases" above.

**An item with many quads deletes again.** A delete's commit guard listed the quads it read one
`VALUES` row per line, and the store's scanner refused that past about twenty triples beyond the
item's own (`MAX_SCAN_BRANCHES`: in the less-than reading of `<`, each row's `#` opened a comment
that the next line closed). Any item with that many labels, comments or links could not be
deleted, and the events above would have put most items that were ever claimed there. The rows
are now one line; an item with hundreds of quads, its literals full of `#`, `<`, quotes and newlines, deletes
(`tests/attribution_events.rs`, `an_item_with_hundreds_of_quads_still_deletes`).

### 0.14.2: one reopen per close, and a delete or purge leaves nothing behind (ledger #2766, #2779, #2780)

Three races found by the check-then-act audit (ledger #2772), each reproduced before its fix.

**One reopen per close (#2766).** 
`reopen` required its item and then wrote unconditionally. Reopening an item that was
already open appended an `open` status event for a close that never happened and reset its
hand-back decision time; concurrent reopens of one closed item each appended an `open`
event; and a reopen landing inside a close's read and update put an `open` event ahead of
the close. Every write of a reopen now carries "the item is closed" in its own `WHERE`, and
the reopen reads back the event it minted to learn whether it was the one. A reopen of an
open item answers `#12 was already open, so the reopen changed nothing`.
`tests/close_race.rs` forces each schedule.

**A purge inside a recoverable delete's window (#2779).** A purge that landed between a delete's read
and its archive left the item's full content in the graveyard under a tombstone that said purged.
Whichever of the two finishes second now cleans up: the purge clears the graveyard again after its
mark, and the delete removes its own archive when it finds the mark. `tests/purge_race.rs`.

**A comment racing a recoverable delete (#2780).** A comment that landed between a delete's read and
its commit stayed in the live graph, where no later purge reached it. A delete now removes the
item's rows only when nothing beyond them matches, and otherwise reads, archives and commits again (at
most 16 attempts, then a `Conflict`). Comments orphaned by earlier versions are not swept up.
`tests/comment_delete_race.rs`.

### 0.14.1: one close per item, and closed items cannot enter flight (ledger #2764, #2765)

A close decides inside its own update: only the update that finds the item open records the
close (its status event and `closedAt`), and only one that finds a claim records the release,
so concurrent closes of one claimed item record one close and one release; the others are
verdict edits and say so (`"already_closed": true` in JSON).

The state Sink now requires open status in its compare-and-set guard when the destination
is in flight. A closed item, including one closed between the read and write, receives a
`Conflict` naming its close reason and time. Transitions to states outside flight still
succeed on closed items. Regression tests pin the refusal and force the close/write race.

### 0.14.0 (published 2026-10-29): close timestamps and daily count series (ledger #2541)

Minor release: additive vocabulary terms, dated status events, `counts` CSV/Turtle
resources, and the explicit `backfill-closed-at` migration command. Reopen removes the
item's current close timestamp while preserving history in events. New bare resource
names `counts` and `backfill-closed-at` are reserved ledger names. No publication is part
of this change. The ledger #2602 follow-up adds `content=all` to migrate every
undated closed item from `updated` in one command, with a count and an idempotent rerun.

Fixed in the same release (ledger #2764): `close` decided from its read of the item, and its
update re-checked only that the item was still live. Concurrent closes of one claimed item
each wrote the release comment, and each appended a `closed` status event and set
`closedAt`; a claim that committed between the read and the update was retracted with no
record. The open-to-closed transition and the release record now carry their condition in
the update's own `WHERE`, and the close reads back what it wrote. A close of an already
closed item still edits the verdict without moving the close time, and now says so: the
plain answer ends `; it was already closed, so only the verdict changed`, and the JSON
answer carries `"already_closed": true`. `tests/close_race.rs` forces both schedules.

### 0.13.1 (2026-10-27): overdue dispatcher hand-backs (ledger #2395)

- Doctor adds `awaiting-stale`, with `awaiting-age=24h` by default and a remedy to check the
  evidence, then close or reject. Hand-backs now stamp `ledger:awaitingAt` atomically; cache
  validity ends when the threshold is crossed.
- Old awaiting markers and unmarked newest `Evidence:` comments have a conservative,
  explicitly inferred fallback. Dispatcher answers, rejections, close and reopen record the
  decision time so older evidence does not reappear after an answer.

### 0.13.0 (2026-10-26): core 0.2.0 streams release (ledger #2261, #2347)

A breaking minor: public API types now come from `ikigai-core` 0.2.0, the streams
release. The old 0.1 requirements excluded 0.2.0 under Cargo's 0.x compatibility rules.
Both store dependencies move to 0.3.0, and the vocabulary to 0.2.0, keeping one core
across normal and development dependencies. Conformance 0.11.0 enables DATATYPES and
FAILURES by default; the suite now requires every check to run instead of expecting
FAILURES to be skipped. No endpoint changes or datatype waivers were needed.

### 0.12.0 (2026-10-13): `labels=` at any length, a goal's children, the hand-back reason (ledger #1452, #1454, #1455)

A minor, because it adds public API: `parent=` on `items` and `count`, the public fields
`Filter::parent` and `Item::children`, and `children` in every item object of the JSON face.
All additive: the JSON schema stays 1, a field is `#[serde(default)]`, and the plain face only
gains `child:` lines on an item that has children. Each item was reproduced first as a test
that failed on 0.11.1.

- ★ **`labels=` takes any number of labels** (ledger #1452). Each label was a triple pattern in
  the main join, and the store refuses a join wider than 32 operands, so `items` and `count`
  refused at 28 labels and `next` at 30, with an error about SPARQL patterns that never named
  `labels=`. The first label is still a pattern, and the rest are one `VALUES` list inside a
  `FILTER NOT EXISTS`, which adds nothing to the join it sits in: `labels=` widens the main
  join by one at any length, measured by the store's own walk. `tests/labels_at_scale.rs` runs
  1, 28 and 100 labels on all three.
- **`parent=` and an item's children** (ledger #1454). See "A goal and its arcs". On 0.11.1
  `parent=` was not an argument and was ignored, so `items parent=1` listed every item.
- **`next` names a hand-back before a claim** (ledger #1455): a handed-back item whose worker
  still holds the claim is `awaiting the dispatcher`, not `claimed by`. See "Handing back".
- ⚠ Not in this release: the dev-dependency `ikigai-conformance = "0.6.0"` is a ceiling below
  0.7.x (ledger #1452's note), left for its own change.

### 0.11.1 (2026-10-13): a deep `blocks` chain, a large ledger, closed items (ledger #1418, #1419, #1420, #1422, #1423)

A patch: five defects an unled audit of 0.11.0 reproduced, each pinned by a test that failed on
0.11.0 because of it, and a new `ikigai-store` floor. No public API changes.

- ★ **`ikigai-store` 0.2.21 is the floor**, a SECURITY floor like 0.2.10 before it, not an API
  one (ledger #1426, #1427, #1428, #1429). A ledger caller holds this ledger's store graph
  grants and can resolve the store's doors directly, and before 0.2.21 a `GRAPH` block (every
  query here is one) and three other wrappers the planner erases hid their patterns from the
  store's join bound, so a query inside every bound could plan uncancellably for minutes. 0.2.21
  also reserves the overdue-evaluation slot at start and bounds `urn:iki:store:load`'s document
  size and XML entity expansion. A caret on 0.2.10 admitted 0.2.21 but did not require it, so a
  consumer's lock could keep an older store under this release. This crate's own queries are
  counted the same under 0.2.21 as under 0.2.19 (each is one `GRAPH` block, whose inside was
  already a join of its own), so nothing here that answered before is refused now.

- ★ **A long `blocks` chain no longer aborts the host** (ledger #1422). The cycle check
  recursed once per link, so a chain about 15,000 long overflowed a 2 MiB stack (a tokio
  worker's) and aborted the whole process on every `next`. It walks with an explicit stack
  now, in the same order, so it names the same cycle. Leverage is computed once for the whole
  graph rather than one walk per item, which was quadratic on a chain (20 s for 10,000 linked
  items against 0.25 s unlinked); the counts, and so `next`'s ranking, are unchanged.
- **`next` answers past about 19,400 open items** (ledger #1423). It listed every open item's
  IRI in one `VALUES` list, which passed the store's 1 MiB SPARQL bound, and refused on every
  call. The lists are split under the bound now (also the JSON face's link numbers and
  comments, and a listing's page); the store's bound is unchanged. Loading labels and links
  is also linear now: two `VALUES` lists in one query were joined in time quadratic in the
  items once they carried links or labels.
- **A hand-back on a closed item is refused** (ledger #1418), `Conflict`, naming the item and
  its state, and writes nothing. It used to write `awaiting` on closed work. See "Handing
  back".
- **A closed item cannot be claimed** (ledger #1419): claim, renew and takeover are refused,
  and the store update requires an open item, so a claim racing a close does not land
  either. See "Claims".
- **`items limit=<the largest count> offset=1`** no longer panics in a debug build or prints
  a wrapped footer in a release one (ledger #1420).

### 0.11.0 (2026-10-12): an agent is its own claim kind (ledger #1329)

A minor, because a public enum gains a variant: `ClaimKind::Agent`, so a consumer's exhaustive
`match` on `ClaimKind` stops compiling. `ClaimKind` is `#[non_exhaustive]` from now on, so the
next kind is not a flag day. Additive otherwise: `ClaimKind::ALL`, `ClaimKind::from_word`, and
`ledger:agent` in this crate's own vocabulary.

- **`agent`** is stamped by a host for an LLM agent, such as a collaborator's Claude in gonk's
  layer mirror, which until now could only be stamped `machine`. An agent acting for a person
  is still `agent`. JSON `claim.kind` says `"agent"`; the graph says `ledger:claimKind
  ledger:agent`. See "Claims".
- **The doctor reports an agent's claim out of flight** as `orphaned`, exactly as it does a
  machine's, and the detail names the kind: `(an agent claim)`. Only a person's own hold
  escapes it, so the new kind lets nothing escape.
- **Fixed on the way:** the Turtle face matched the kind word against a list of its own, so a
  kind it did not list was silently dropped from the graph face. It now parses through
  `ClaimKind`.

### 0.10.0 (2026-10-11): an `about` grant without close; digest-keyed IRIs are the key contract (ledger #1315)

A minor, because `item:{id}:about` declares a different floor (`urn:cap:ledger:*`, as `claim`,
`comment`, `close` and `reopen` do since 0.7.0), and that over-offers it to read and delete
holders; enforcement is exact. Additive otherwise: a grant, `CAP_ABOUT`, `Ledger::cap_about`.

- **`urn:cap:ledger:about:{ledger}`** adds and removes an item's `about` edges at
  `…:item:{id}:about`, and nothing else, so a process that records where work went (gonk's
  layer mirror noting its offer) needs no close grant. `write:{ledger}` still covers it; the
  worker grant does not include it. The item Sink's own `about=` stays under write.
  `tests/about_grant.rs`.
- **Keys: the digest fallback is the contract**, not a wider alphabet. An IRI that is not a
  legal key is keyed as `{prefix}sha256:{hex}` with the IRI in the text; `parse_key`'s refusal
  says so. See "Keys: file once, under your own name".
- Since 0.9.0, tests and documentation only: the read row alone reads every read, `next`
  included (ledger #1220, `tests/read_grants.rs`); routing a filed item is a label edit
  (ledger #1234, `tests/label_edit.rs`).

### 0.9.0 (2026-10-10): `count`, the total without the corpus check (ledger #1128)

A minor, because it adds a resource and reserves a ledger name (`count`; `ledger::RESERVED` is
now 21 words). Additive otherwise: every existing face is byte for byte what 0.8.0 served.
⚠ Neither 0.7.0 nor 0.8.0 was published to crates.io (the latest there is 0.6.2), so 0.9.0
carries both of them as well.

- **`urn:iki:ledger:{ledger}:count`** (read grants): how many items a filter admits, and
  nothing else. The same filter arguments as `items`, parsed by the same function and counted
  by the same query, so the number is `items`' `total` exactly; plain face the bare number,
  JSON face `{schema, ledger, total}` (`json::CountDocument`), no Turtle. Reading the total
  through `items limit=1` ran the corpus check behind `unreadable`, two scans of the whole
  graph and ~60% of the read; `count` costs the COUNT alone, ~16x less at 3000 items. See
  "The JSON face".
- **`tests/listing_cost.rs`**, an ignored harness that times each listing face and its parts
  over a kernel that caches nothing.

### 0.8.0 (2026-10-10): a hand-back is a state, and the holder is the caller's principal (ledger #1199)

A minor, because behavior changes: `next` no longer offers an item awaiting its dispatcher, a
dispatcher's comment clears a hand-back, and a claim taken as a principal is no longer released
by any claim-grant holder. Additive otherwise: two arguments on `comment`, two terms, three JSON
fields, a doctor check. `ikigai-core` 0.1.93 is the floor (`Capability::principal`).

- **`comment handback=true`** (comment grant) marks the item `ledger:awaiting
  <urn:iki:ledger:awaiting:dispatcher>` in the same update as the comment; `next` excludes it
  (`why: "awaiting-dispatcher"`). Close, reopen, `rejects=true`, or any comment from a caller
  holding the close grant clears it. On every face; the doctor no longer calls a handed-back
  in-flight item `abandoned`, and reports `awaiting-closed`. See "Handing back".
- **Holder = principal**: a claim under a capability carrying a principal records
  `ledger:claimPrincipal`; releasing it needs a capability acting as that principal, or the
  dispatcher's override (`close:{ledger}` or `write:{ledger}`), with or without `from=`. Another
  principal under the same holder name cannot claim or renew it. A host without principals is
  unchanged. See "Claims".
- **American spelling** in output: the label answer says `labeled`/`unlabeled`.

### 0.7.0 (2026-10-10): per-verb grants for claim, comment and close; keyed comments; a close releases the claim (ledger #1178, #1143, #1147)

A minor, because behavior changes: a close now releases the claim it finds (recorded as a
comment), and `claim`, `comment`, `close` and `reopen` declare a different floor. Additive
otherwise: three grants, a `key` on `comment`, a `released` field on the close answer, a term.

- **`urn:cap:ledger:{claim,comment,close}:{ledger}`**, so a worker can claim, renew, release and
  comment without being able to close, relabel, edit or file; `write:{ledger}` still covers all
  three, so no grant changes meaning. The worker grant is published line by line in "What is
  enforced, and where". ⚠ Those four actions now DECLARE `urn:cap:ledger:*` (core has no
  one-of `requires`), which over-offers them to read and delete holders; enforcement is exact.
- **`comment key=<k>`**: a replay writes nothing and answers `existing`, in one guarded update
  (`ledger:commentKey`, a name apart from an item's `ledger:key`).
- **A close releases the claim** in the same update; `released <holder>` in the plain answer,
  `released` in JSON, and a comment naming who held it. A release needs only the claim grant,
  whoever holds the claim (a holder is free text).
- **Claim compare-and-sets**: `delete …:claim from=<holder>` releases only while that holder
  still holds the claim, and `claim renew=true` extends only a claim the holder holds now, so a
  worker that lost its claim cannot drop the new holder's or silently re-take the item. Both
  opt-in; a release without `from=` still drops whoever holds the claim.

### 0.6.2 (2026-10-10): `ikigai-store` 0.2.10 is the floor, so a ledger's grants are no network egress (ledger #1085)

A patch: no resource, face, argument or byte changes, and no `src/` change. The `ikigai-store`
floor moves from 0.2.2 to 0.2.10, a SECURITY floor. Every ledger caller holds this ledger's
store graph grants, and with them can resolve the store's graph doors directly; up to 0.2.9,
in a host with `oxigraph/http-client` unified on (`ikigai-cli`), a `SERVICE` or a
`LOAD … INTO GRAPH` sent there was an outbound request. Reproduced under exactly the
published grant list against a local stub (three `POST`s from the read doors, a `POST` and
two `GET`s from the update door); none on 0.2.10. See "SPARQL never leaves the process" above.
New test gate `http-client` (no code path is cfg'd on it), which CI runs.

### 0.6.1 (2026-10-10): a real id nonce in the browser (ledger #797); a page says it is one, `about` on its own, true `ledger` summaries (ledger #419, #398, #425)

A patch, by the JSON face's rule: fields and a resource ADDED, nothing renamed, removed or
retyped (`model::Filter` and `json::ItemsDocument` are `#[non_exhaustive]`).

- **`items` states the page and the total** (ledger #419). It said `50 item(s)` — a page's
  length worded as a count — over a ledger of 385, and a reader reported it seven times
  smaller than it was. A page smaller than the set now ends `1–50 of 385 item(s) — pass
  offset=50 for the next page, or a larger limit=`; the whole set on one page keeps the
  `N item(s)` line. The total is a COUNT query (`model::count_items`), never the page's
  length. New `offset=` (refused when not a count), counted in ITEMS: the page's IRIs are
  grouped by subject before `LIMIT`/`OFFSET`, so an item a hand edit gave two rows takes one
  slot on one page. JSON gains `total` and `offset` (`#[serde(default)]`, so a 0.6.0 document
  still deserializes, with `total: None`). The Turtle face is still the page's items alone:
  it has no count, because carrying one needs a vocabulary term. `next` already stated its
  ready count beside the ranking and is unchanged.
- **`about` without resending the body** (ledger #398). The engine's `sink` always sends
  `content`, empty when nothing is piped, so `sink …:item:12 priority=3` arrived with
  `content=""` and was refused as a blank title: no scalar edit was possible from the command
  line without retransmitting the title and body. A blank `content` now changes neither, so
  `priority=`, `about=` and `revision=` can each be set alone; a blank `content` with nothing
  else is still refused. And **`…:item:{id}:about`** (Sink, Delete) adds and removes targets
  as a resource of their own — `sink urn:iki:ledger:item:12:about urn:agents:session:…` —
  closing the "no `about` removal" omission. An item PART, so no new word is reserved.
- **Every `ledger` summary names its own resource** (ledger #425). One shared summary named
  `urn:iki:ledger:append` as the default-ledger form on every endpoint, and an agent that
  believed it on `comment` filed a junk item instead of a comment. `item=`'s summary now names
  the item IRI in its named form too. `tests/contract_and_paging.rs` holds every binding's
  summary to that binding's own pattern.

**The id nonce (ledger #797).**

On `wasm32-unknown-unknown` the id nonce now comes from `getrandom` over the JS `crypto`
object. `std` has no entropy source there, so `RandomState` was seeded identically in every
instance, and every browser load of the same module drew the same nonce: two loads filing one
item under one frozen clock minted the same IRI (reproduced under node). Native and WASI are
unchanged, byte for byte. A failed draw is refused as an endpoint error rather than replaced by
a constant. New target-only dependency: `getrandom` 0.3.4 with `wasm_js`, already in the graph
through oxigraph's `js` face.

### 0.6.0 (2026-10-09): `space()` names itself `urn:iki:space:ledger` (ledger #987)

No resource, face or byte changes. `space()` now claims `urn:iki:space:ledger`
(`ikigai_ledger::SPACE_ID`), so `urn:kernel:topology`, the space diagrams and
`Resolved::answered_by` name it instead of a skolem, and the cache partitions on that name.
**A minor release** because every host that binds `space()` sees that change; a host that
binds `space_with(…)` or `space_with_policies(…)` sees none, since those claim no name. Floors:
`ikigai-core` 0.1.89, where a later `bind` drops a space's name.

### 0.5.0 (2026-10-09): lifecycle state, assertions, leases and the doctor (ledger #775)

kata-flight's ledger seams, steps 1 and 2. Additive in behavior — every request 0.4.2 accepted
answers the same bytes in the plain face, and the JSON face gains one field — but **a minor
release**, because three public constants change type: `ledger::RESERVED` gains `lifecycle`
(20 words, with `doctor`), `vocabulary::STRUCTURAL_CLASSES` gains `Lifecycle`, `LifecycleState`
and `ClaimKind` (13), and
a `[&str; 18]` binding of the old array stops compiling; `select::Excluded` gains a variant
(and becomes `#[non_exhaustive]`). And `lifecycle` and `doctor` are now reserved ledger names:
a ledger called `lifecycle` could not be told apart from `urn:iki:ledger:lifecycle:{name}`,
and `doctor` joins every other action word.

- **`…:item:{id}:state`** (Source, Sink): one state or none (`filed`), moved by a compare-and-set
  in one store update; a lost race is a typed `Conflict`. See "Lifecycle state".
- **`urn:iki:ledger:lifecycle:{name}`** (Source, Exists): the lifecycles a host offers; the
  built-in is `kata-flight`. `SpaceConfig` and `space_with` take a host's own.
- **Claims** (step 2): `lease=`, a host-stamped kind (`SpaceConfig::claim_kind`, default
  `machine`), `takeover=true from=<holder>` for an expired lease, and every take is now one
  guarded store update. `next` excludes an expired lease as `lease-expired`. See "Claims".
- **`…:{ledger}:doctor`** (Source): orphaned, abandoned, lease-expired, unknown-state and
  two-states, as stored SPARQL, read-only. See "The doctor".
- **Assertions** (Exists): `…:item:{id}:state:{value}`, `…:holder:{holder}`, `…:closed`.
- **JSON**: every item object gains `state`; `claim` gains `kind`, `expires` and `lease`;
  `next`'s exclusions gain `expires` and the `why` `lease-expired`; the doctor serves its own
  document. The plain item detail gains a `state:` line, only
  for an item that has one.
- Vocabulary: `ledger:Lifecycle`, `LifecycleState`, `hasState`, `order`, `inFlight`, `drain`,
  `state`, `stateAt`, `stateToken`; `ClaimKind`, `machine`, `person`, `claimKind`, `lease`,
  `leaseExpires`.

### 0.4.2 (2026-10-07): one bad timestamp no longer drops an item (ledger #866)

A patch, by this crate's reading of the JSON face's rule (a field ADDED, nothing renamed,
removed or retyped). On 0.4.1 an item whose `dcterms:modified` or `dcterms:created` was not a
readable `xsd:dateTime` (a hand edit through `urn:iki:store:graph-update`, say
`dcterms:modified "yesterday"`) was left out of `items` with a footer, left out of the Turtle
face and out of `next` with no word at all, and refused at its own IRI. Out of `next` was the
expensive one: the item's `blocks` edges went with it, so what it blocked was offered as
ready. Now the timestamp is read as absent and the other one stands in (see "Assume an editor
got there first"), the item is listed everywhere, and every face names the defect: JSON items
gain a `defects` array (`#[serde(default)]`, so a 0.4.1 document still deserializes), and
`model::Item` gains `defects` (it is `#[non_exhaustive]`, so adding a field breaks no one).
`model::defects` now reports only what the readers drop: no readable timestamp, no readable
number, no title or status. Two side effects, both fixes: an item with two `dcterms:modified`
values was listed twice and is now listed once, with the latest; and a ledger `Sink` on such
an item now succeeds and repairs the stamp, where 0.4.1 refused it.

### 0.4.1: a keyed append whose key is taken answers without a write (ledger #822)

A patch. On 0.4.0 a keyed append whose key was already taken still sent its guarded update; the
update wrote nothing, but the kernel cuts the target of every SUCCESSFUL mutating request, so
every replay (a hook re-run, an import or a spec sync run again) invalidated every cached read
of the ledger (`next`, `items`, item faces). `append key=` now looks the key up first and, when
it is taken, answers `#N <iri> existing <state>` (JSON `outcome: existing`) with no store write
at all. Safe because a key never becomes free again (a delete moves it onto the tombstone, a
purge keeps it). A key read as free still goes through the guarded update, so concurrent appends
still file exactly once; only the race's loser still cuts (rare, and correct). A real filing
does one extra cacheable read. No API change.

### 0.4.0: a keyed append and a JSON face (ledger #779)

Additive in behavior — every request 0.3.0 accepted answers the same bytes in the plain
face — but **a minor release, not a patch**, for one reason: `model::Item` gains a public
`key` field and `model::Filter` a public `key` filter, and both are constructible structs,
so a struct literal outside this crate stops compiling. No consumer in the ecosystem builds
either (searched), but a `"0.3"` pin will not pick this up, which is the point of the rule.
And since this release breaks that pin anyway, `model::Item` and `model::Filter` are now
`#[non_exhaustive]`: outside this crate build a `Filter` from `Filter::default()` and set
its fields, and read an `Item` rather than constructing one, so the next field is a patch.

- **`append key=`**: at most one item per key per ledger, checked and filed in one store
  update; a taken key answers the existing item (`#N <iri> existing <status>`). A deleted
  item's key stays taken. See "Keys" above.
- **Lookup by key**: `urn:iki:ledger:{ledger}:item:key:{key}`, `item=key:{key}`, and the
  `items key=` filter. `ledger:key` is in the vocabulary, with no `rdfs:domain` (the item and
  its tombstone both carry it, as with `ledger:number`).
- **`as=application/json`** on `items`, `item:{id}` and `next`, and on the answers of
  `append`, `comment`, `close` and `link`: schema 1, typed in `ikigai_ledger::json`.
- An item's plain detail shows `key:` after `iri:` when it has one; nothing else in the
  plain face changed.

### 0.3.0: the fixes from an unled audit of 0.2.1

Every item below was reproduced against 0.2.1 by a test that failed because of it
(`tests/data_safety.rs`, `tests/next_whole_ledger.rs`, `tests/audit_minors.rs`). What an
operator or a host has to know:

- **Grants.** Purge now needs the graveyard's READ grant too —
  `urn:cap:store:read:graph:urn:iki:ledger:graph:{ledger}:deleted` — eight tokens per ledger
  instead of seven. Without it purge refuses before touching anything, naming the token.
- **`ikigai-core` 0.1.80 is the floor**, for `Error::Conflict`: a claim held by someone else
  is now a conflict, not the transient `Unavailable` a circuit breaker counted.
- **Ids.** New ids are 23 characters (time, then a per-process sequence) and unique by
  construction; 0.2.1's identical filings or notes in one millisecond collided. Old ids stay
  valid. A selection's IRI carries a digest of its content.
- **Purge reaches a deleted item**, through its tombstone, which gains `ledger:purgedAt`,
  `ledger:purgeReason` and `ledger:purgedBy`.
- **A delete removes exactly what it archived**; a write that races it is kept, live.
- **`next`** computes blocked, cycles and leverage over every open item and narrows by the
  filters afterwards; it is cached until a write or until its policy's answer could change
  (`OrderingPolicy::valid_until`, whose default — for a host policy that does not implement
  it — is "do not cache").
- **Refused now, where 0.2.1 substituted or accepted:** an unknown `deferred=`, a `limit=`
  that is not a count, a label containing a comma (adding one; removing one still works), a
  claim holder named `none` or `any`, and `append kind=` naming one of this crate's own
  structural classes.
- **Answered differently:** `Exists` is `false` only for a missing item — a denial or a
  missing store is an error; a deleted item's number answers NotFound naming its
  tombstone; `urn:iki:ledger:item:{n}` works as an `item=` argument; a named ledger's `next`
  spells its own numbers (`acme#1`); `ledger:number` has no `rdfs:domain`, so a tombstone is
  never inferred to be an item.

### 0.2.1 made the published grant list true for `item:{id}` as well

A patch, and a narrowing: `urn:iki:ledger:{ledger}:item:{id}`'s `Source` and `Exists`
declared the broad `urn:cap:store:read` where every other read declared the per-graph
family. A caller who held the broad token still works — it is a *declaration* that got
narrower, not an enforcement that got stricter — and a caller holding only what the grant
table above publishes starts working, which it should have done in 0.2.0.

The line was one token. The reason it survived is the part worth recording: the two
authoring forms of the same idea (flat on a single-authority endpoint, per-verb on
`item:{id}`, whose four verbs carry three authorities) each held their own literal, and one
of them was never revisited when 0.2.0 narrowed the other. They share one list now, and
`tests/grants.rs` checks every action against the published table instead of against root.

### 0.2.0 renamed every resource and every grant, and narrowed the store's

Named ledgers moved the IRIs and this crate's capability tokens; taking `ikigai-store`'s
narrow doors replaced the store tokens a caller must hold. 0.2.0 is a breaking change to
both sets, and the two landed together **on purpose** — 0.1.0 was published the day before,
so doing them in one version changes an operator's grant list once instead of twice:

| 0.1.0 | 0.2.0 |
| --- | --- |
| `urn:iki:ledger:append` | unchanged — it now means the ledger `default` |
| `urn:iki:ledger:item:{id}` | resolves, but items are *minted* at `urn:iki:ledger:default:item:{id}` |
| `urn:iki:ledger:graph` | `urn:iki:ledger:graph:default` |
| `urn:iki:ledger:graph:deleted` | `urn:iki:ledger:graph:default:deleted` |
| `urn:iki:ledger:counter` | `urn:iki:ledger:default:counter` |
| `urn:cap:ledger:write` | `urn:cap:ledger:write:default` |
| `urn:cap:store:read` | `urn:cap:store:read:graph:urn:iki:ledger:graph:{ledger}` |
| `urn:cap:store:write` | `urn:cap:store:write:graph:urn:iki:ledger:graph:{ledger}` — plus the `…:deleted` twin for delete and purge |

⚠ The last two rows are **not** a rename: a host that leaves the old broad tokens in place
finds that ledger writes stop working, because `urn:iki:store:graph-update` takes the
per-graph grant and nothing else. That is deliberate on the store's side — a narrow door
accepting a broad key would make every declaration in this crate a lie. `ikigai-store`
**0.2.2 is the minimum**; against 0.2.0 or 0.2.1 the reads have no door to go through.

There is **no migration code**, deliberately: nothing depends on 0.1.0, so a host with data
rewrites the graph and the subject prefix by hand rather than carrying a converter nobody
will ever run twice.
