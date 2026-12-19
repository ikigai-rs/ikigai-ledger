# Design: a declared condition, for close and for readiness

Status: **approved; steps 1 and 2 built, step 3 in review** (ledger #4825, ledger #4826 and ledger #5136; step 3 under the hub's option A: admitting a link admits the mirrored close reason and evidence IRIs).
Step 1 includes computed waiting and stuck states (ledger #4830, in 0.27.8).
The spike was ledger #4754. Brian approved the spike on 2026-12-06 as a design note only, asked that it design the condition
language once, for the readiness condition ("hold until a condition holds") too, and then
approved the build. Step 1, the close condition in one ledger, is built as the Recommendation
lists it, with the decisions ledger #4825 settled: the Sink is `acknowledgment`, the release is a
patch (0.27.6), the declaration's rules are checked in Rust and published as
`ledger:ConditionShape`, only `reason=done` is governed, the shipped kinds are offered and not
registered by default, a principal party is one principal IRI, `when=ready` is refused, and an
item party in another ledger counts as missing. The built missing query is
`src/condition/missing.rq`. It differs from the text below in three ways. It names each link
inside its own `UNION` branch, since a `FILTER` on the outer `?link` there runs before `?link` is
bound (so the reverse `related` branch below never matches). It adds the parties in another
ledger. And every pattern in it names a constant of the item or sits beside a `VALUES` list of
the IRIs it may match (the condition, its requirements, the parties, their status events, the
item's mirror and link nodes, the acknowledgments and their withdrawals), which the ledger reads
first through the published `src/condition/lists.rq`; a last branch answers a row for anything
written since that read the lists would miss, so a stale list fails closed. That keeps a close's
check in proportion to its item and its parties, never the ledger (see "Cost" below).
Step 2 evaluates the same missing rules in a single graph-scoped SELECT over open items with
`readyWhen`, without the transactional copy lists or stale-list guard. `next` and the
inventory use the same eligibility rules. Step 3 (mirroring close evidence) is not built.

## The claim, reproduced

Some work is done only when several parties have each confirmed their part. A contract change in
a shared library lands. Then every repository that depends on it moves its pin and reports its
own green CI, and only then is the change done. Today a dispatcher script checks this by hand
before it calls `close`, so the condition lives in the script and not in the item.

On `main` (`fc3daa4`) the claim holds. `tests/close_condition_gap.rs` pins it, and the build that
follows this note should turn each of these tests around:

- **Nothing in the item says what "done" requires.** `#1` has two children by `parent`. `#2` is
  closed `done` with no evidence and `#3` is still open. `close item=#1` answers `closed #1
  (done)` all the same
  (`a_parent_closes_done_while_a_child_is_open_and_another_has_no_evidence`).
- **A write shape cannot carry the condition.** Write shapes (ledger #3724) are the strongest
  check a host can configure on a close today, and they have three limits:
  - The shape sees only the close's would-be status event, not the store. A refusing shape that
    asks for the closed item's title (`( ledger:onItem dcterms:title )`, `sh:minCount 1`) refuses
    the close of an item that has a title, because the title is not in the graph the shape is
    given (`a_shape_that_reads_the_item_sees_only_the_would_be_event`).
  - The validator this ledger builds against (`ikigai-shacl` with default features off) refuses
    an inverse path, so a shape that walks from the item to its children cannot even be loaded.
  - A shape that cannot be loaded refuses nothing. The close of `#1` lands with `#3` still open,
    and only the trace says why: `ledger-shape-unloaded`
    (`a_shape_over_the_children_cannot_be_loaded_and_so_refuses_nothing`; the general case is
    `tests/write_shapes.rs`).

  A condition that must hold before a close has to read the store, and it must fail closed. A
  write shape does neither.
- **The pieces exist, but nothing joins them.** A close already records its evidence
  (`ledger:evidence` on the `ledger:StatusEvent`, ledger #2842). Comments already record a
  verified committer (`ledger:committer`, ledger #2827). Links (`parent`, `related`, `blocks`)
  and labels already pick out the parties. What is missing is a declaration on the item that
  joins them, and a close that reads it.

## One condition, two uses

A **condition** is a conjunction of **requirements**. Each requirement names:

1. a **party set**: who must have done their part. That is either the items linked to this item
   by one link type, optionally only those with one label, or a list of principals; and
2. the **evidence kinds** each party's part must carry: for example a pull request and a CI run,
   or none at all for a bare approval.

A requirement holds when its party set is at least as large as its minimum and every party has
**acknowledged** with every kind. The condition holds when every requirement holds.

The same condition answers both questions the ledger has been asked:

| use | item edge | checked by | when it does not hold |
| --- | --- | --- | --- |
| close condition | `ledger:closeWhen` | `close` with `reason=done`, inside the close's update | `Conflict`, naming what is missing; a dispatcher may override with a reason unless the condition forbids it |
| ready condition | `ledger:readyWhen` | `next`, the inventory's ready count, and the first `claim` | the item is not offered or claimed: `not #12: waiting on its ready condition: …` |

One language serves both because both ask the same question of the same data: "has every party
done its part, with this evidence?" They differ only in which verb reads the answer. A ready
condition is the readiness item's "hold until a condition holds": the hold is a ready condition
whose requirement is a principal's acknowledgment (an approval), or a set of items closed with
evidence. It is not a timer, for the reason `ledger:deferred` gives: readiness that turns on the
wall clock goes stale in the cache with no thread to cut it.

The two edges stay separate on an item. An item may carry neither, one or both, and each is its
own node, so a ready condition can be removed without touching the close condition.

## Representation

### Vocabulary

Every new term lives in `src/vocabulary.ttl` under `ledger:`, like the rest.

| term | kind | meaning |
| --- | --- | --- |
| `ledger:Condition` | class | A declared condition on one item. Skolemized as `{item}:condition:{when}:{id}`, where `{when}` is `close` or `ready`. |
| `ledger:closeWhen`, `ledger:readyWhen` | property, item to `ledger:Condition` | The item's close or ready condition, at most one of each. |
| `ledger:Requirement` | class | One part of a condition. Skolemized as `{condition}:requirement:{n}`, so its IRI changes whenever the condition is declared again. |
| `ledger:requires` | property, condition to requirement | Repeatable; every requirement must hold. |
| `rdfs:label` | on a requirement | Its name in words, shown on every face (`each dependent repository moves its pin`). Required. |
| `ledger:partyLink` | property, requirement to one of `ledger:parent`, `ledger:related`, `ledger:blocks` | The parties are the items linked to the condition's item by this link (see "Item parties"). |
| `ledger:partyLabel` | property, requirement to a label literal | Optional, at most one, only with `ledger:partyLink`: only linked items holding this label are parties. |
| `ledger:partyPrincipal` | property, requirement to a principal IRI | Repeatable. The parties are these principals (see "Principal parties"), each the principal's own IRI, as a capability carries it: the scope form `urn:cap:principal:{iri}` is refused, naming the IRI to give. A requirement has `partyLink` or `partyPrincipal`, never both. |
| `ledger:evidenceKind` | property, requirement to an evidence kind IRI | Repeatable, possibly none. Every party's part must carry evidence of every kind listed. |
| `ledger:minParties` | property, requirement to `xsd:positiveInteger` | Optional, default 1. A requirement whose party set is smaller does not hold. For principal parties it is always the number listed. |
| `ledger:overridable` | property, condition to `xsd:boolean` | Optional, default true. False forbids a close that overrides this condition (see "Override"). Not meaningful on a ready condition, and refused there. |
| `ledger:Acknowledgment` | class, `rdfs:subClassOf ledger:Comment` | A principal party's part, recorded as a comment on the condition's item. Written with both types, as a dispatch note is. |
| `ledger:acknowledges` | property, acknowledgment to requirement | Which requirement this acknowledgment is for. |
| `ledger:evidence` | existing property | Now also on an acknowledgment. Its `rdfs:comment` widens from "on that close's StatusEvent" to "on a close's StatusEvent or an acknowledgment". |
| `ledger:withdraws` | property, comment to acknowledgment | A party taking back its own earlier acknowledgment. The withdrawing record is a plain `ledger:Comment`, not an acknowledgment, so it never counts as one; it takes effect only when its committer made the acknowledgment it names. |
| `ledger:EvidenceKind` | class | A host-registered kind of evidence: `rdfs:label` in words (`a pull request`) and `ledger:iriPattern`. |
| `ledger:iriPattern` | property, kind to `xsd:string` | An XPath regular expression (SPARQL `REGEX`) that an evidence IRI of this kind matches. |
| `ledger:overrodeCondition`, `ledger:overrideReason`, `ledger:overrodeMissing` | on a `ledger:StatusEvent` | A close that overrode its condition: which condition, the closer's reason in words, and each party that was still missing. |
| `ledger:ConditionShape` | `sh:NodeShape` | The declaration's shape, published beside `ledger:DecisionShape`. |

`editKind` gains the literals `condition` and `uncondition`, so a declaration and a removal each
leave an `EditEvent` with a committer, as a label does.

### A declaration, as data

A dispatcher who files the contract change declares, in Turtle, what done means. Blank nodes
are skolemized by the ledger, and the request names no IRI of its own:

```turtle
@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .

[] a ledger:Condition ;
   ledger:overridable true ;
   ledger:requires [
       rdfs:label "each dependent repository moves its pin" ;
       ledger:partyLink ledger:parent ;
       ledger:partyLabel "pin-move" ;
       ledger:minParties 3 ;
       ledger:evidenceKind kind:github-pull, kind:github-actions-run
   ] , [
       rdfs:label "the library's owner signs off" ;
       ledger:partyPrincipal <urn:iki:host:gonk:client:4f1c…>
   ] .
```

Stored, it reads (prefixes as above, plus `xsd:` and `dcterms:`):

```turtle
<urn:iki:ledger:default:item:01m…> ledger:closeWhen <urn:iki:ledger:default:item:01m…:condition:close:01n…> .
<urn:iki:ledger:default:item:01m…:condition:close:01n…> a ledger:Condition ;
    ledger:onItem <urn:iki:ledger:default:item:01m…> ;
    ledger:overridable true ;
    ledger:requires <…:condition:close:01n…:requirement:1>, <…:condition:close:01n…:requirement:2> ;
    ledger:committer <urn:iki:host:gonk:client:…dispatcher> ;
    ledger:committedAt "2026-12-06T18:00:00.000Z"^^xsd:dateTime ;
    ledger:itemRevision 7 .
```

`ledger:onItem` on the condition means delete, archive and purge take it with the item, as they
take every event, with nothing new to write.

### Checking the declaration: SHACL, in the process

`ledger:ConditionShape` states the declaration's rules: one or more requirements; each with one
`rdfs:label`, exactly one of `partyLink` and `partyPrincipal`, `partyLabel` only beside
`partyLink` and matching the label grammar, `minParties` a positive integer, and each
`evidenceKind` an IRI. It is the published contract, readable and testable with any SHACL
validator. The ledger does **not** delegate this check to `urn:shacl:validate`, because a write
shape fails open and a declaration must not. It checks the same rules in Rust before anything is
written, and a test validates a corpus of good and bad declarations with both `ikigai-shacl` and
the ledger, and requires that they agree. Two rules need the store and are the ledger's alone: an
evidence kind must be registered on this host, and a principal party must be a principal IRI.

### Evidence kinds: host configuration, matched by IRI

The ledger never fetches evidence (ledger #2842: "stored as given and never fetched"), so a kind
can only be a form of IRI. A host registers kinds as it registers policies and lifecycles, and
each is a resource, `urn:iki:ledger:evidence-kind:name:{name}` (Source and Exists, under any
`read:*`), so the manifold advertises which kinds exist and what each matches. Kinds are host
configuration and not in the graph, so a ledger cannot redefine what "a CI run" means by
writing a triple.

The crate ships the three kinds the release cascade needs, which a host may register or replace:

| name | label | pattern |
| --- | --- | --- |
| `github-pull` | a pull request | `^https://github\.com/[^/]+/[^/]+/pull/[0-9]+$` |
| `github-commit` | a commit | `^https://github\.com/[^/]+/[^/]+/commit/[0-9a-f]{7,40}$` |
| `github-actions-run` | a CI run | `^https://github\.com/[^/]+/[^/]+/actions/runs/[0-9]+(/job/[0-9]+)?$` |

⚠ **The ledger checks who acknowledged and the form of the evidence, not what the evidence
says.** A merge commit cannot be told from any other commit by its IRI, and a CI run's IRI does
not say it was green. The kind says "a CI run"; that it passed is what the party asserts, and the
verified committer is who is accountable for the assertion. A host that needs the run to have
passed must check it before the party acknowledges, as a dispatcher script does today, and can
then require the acknowledgment to come from that checker's principal.

## Parties and their acknowledgments

### Item parties: a close is the acknowledgment

When a requirement has `ledger:partyLink`, its parties are items of the same ledger:

- `ledger:parent`: the items whose `parent` is this item (its children);
- `ledger:related`: the items related to this one, in either direction, as `related` is read;
- `ledger:blocks`: the items that block this one.

`ledger:partyLabel`, when present, keeps only the items that hold that label. The set is read
when the condition is checked, not frozen at declaration, so a repository's item filed later
joins it.

An item party has done its part when its **standing close** (its latest `ledger:StatusEvent` by
`ledger:eventSequence`, closing it, with no reopen after) has reason `done` and carries at least
one `ledger:evidence` matching each required kind. No new record is needed: the party's own
close is the acknowledgment, and it already records who made it. That is the close's
`ledger:committer`, which held `close:{ledger}` or `write:{ledger}` on the party's ledger. So the
party item's dispatcher closes it with `evidence=` the PR and the CI run, as it already does, and
the condition on the parent sees that.

### Principal parties: an acknowledgment, as a comment of its own kind

When a requirement has `ledger:partyPrincipal`, each party is a principal, and records its part
through a new Sink:

```text
$ sink urn:iki:ledger:acknowledgment item=12 requirement=2 evidence=https://github.com/acme/lib/pull/88 <<< "Signed off for the 2.0 contract."
acknowledged #12 for "the library's owner signs off" as urn:iki:host:gonk:client:…4f1c: nothing more is needed from this party
```

- **Who made it is the verified committer, and nothing else.** An acknowledgment counts for the
  principal its capability carried (`ledger:committer`), never for an `author=`: a delegate's
  acknowledgment counts for the delegate. A capability without a principal (root, or a host
  whose door mints none) cannot acknowledge, and is refused, because the record could not say
  who made it. The ledger compares IRIs and reads nothing else, so this needs no participants
  graph.
- **Only a listed party may acknowledge.** An acknowledgment from a principal that the
  requirement does not list is refused, naming the parties. It would count for nothing, and
  storing it would let a dashboard show it beside the real ones.
- **Evidence is optional and joins up.** An acknowledgment may carry some of the kinds; a party's
  kinds are the union over its acknowledgments that nobody withdrew. So a PR now and the CI run
  later is two acknowledgments, and the answer says what remains.
- **Withdrawing.** `acknowledgment item=12 withdraw=<acknowledgment IRI>` writes a comment (not an acknowledgment)
  with `ledger:withdraws` that IRI. Only the principal that made it may withdraw it, and the
  missing query also counts a withdrawal only from that principal, so a record written around
  the ledger cannot withdraw another party's part. Comments are append-only, so nothing is
  deleted.
- **It is tied to the requirement, not to the item.** `requirement=` takes the requirement's
  number in the condition (`1`, `2`) or its IRI. `ledger:acknowledges` stores the IRI. Declaring
  the condition again mints new requirement IRIs, so acknowledgments made against the old
  declaration stop counting. They stay in the item's comments as history.
- **Under the comment grant**, `comment:{ledger}` or `write:{ledger}`, as `decision` is. Being a
  party is enrollment in the condition, not a capability, so it needs no grant per party.
  Otherwise it behaves as a comment: `key=` and `idempotency-key=` replay it, `epoch=` fences it,
  and delete, graveyard and cache treat it as a comment.
- **An acknowledgment on an item party's requirement is refused** with the remedy: that
  requirement is met by closing each party item with its evidence.

## The check: one SPARQL template

The ledger evaluates a condition with one fixed query, the **missing query**. It holds the
item's IRI, each requirement's IRI and each kind's pattern, and the ledger binds them; nothing
in the query is supplied by a caller. It answers one row per thing that is missing: a
requirement with too few parties, a party item that is open or not closed `done`, or a party
and a kind it has not shown. Here is the template for one ledger graph, which anyone holding
the graph's read grant can run through `urn:iki:store:graph-select` to audit the ledger's
answer:

```sparql
PREFIX ledger: <https://ikigai-rs.dev/ns/ledger#>
PREFIX kind: <urn:iki:ledger:evidence-kind:name:>
SELECT ?req ?party ?why ?kind WHERE {
  GRAPH <urn:iki:ledger:graph:default> {
    VALUES ?item { <urn:iki:ledger:default:item:01m…> }
    ?item ledger:closeWhen ?condition .            # ledger:readyWhen for the ready condition
    ?condition ledger:requires ?req .
    {
      # Item parties: too few of them. The subquery finds its item through the condition,
      # since a subquery does not see the outer ?item.
      ?req ledger:partyLink ?link .
      OPTIONAL { ?req ledger:minParties ?declared }
      {
        SELECT ?req (COUNT(DISTINCT ?p) AS ?n) WHERE {
          ?c ledger:requires ?req ; ledger:onItem ?it .
          ?req ledger:partyLink ?l1 .
          OPTIONAL { ?req ledger:partyLabel ?label1 }
          OPTIONAL {
            { ?p ?l1 ?it } UNION { ?it ledger:related ?p . FILTER(?l1 = ledger:related) }
            FILTER(!BOUND(?label1) || EXISTS { ?p ledger:label ?label1 })
          }
        } GROUP BY ?req
      }
      FILTER(?n < COALESCE(?declared, 1))
      BIND("too few parties" AS ?why)
    } UNION {
      # Item parties: each one, and what it lacks.
      ?req ledger:partyLink ?link .
      OPTIONAL { ?req ledger:partyLabel ?label }
      { ?party ?link ?item } UNION { ?item ledger:related ?party . FILTER(?link = ledger:related) }
      FILTER(!BOUND(?label) || EXISTS { ?party ledger:label ?label })
      # One candidate row per way to fall short; the FILTER below, which sees ?party bound,
      # keeps the ones that hold. (A FILTER alone inside a UNION branch would run before
      # ?party is bound, and miss every open party.)
      { BIND("open" AS ?why) } UNION { BIND("closed, not done" AS ?why) }
      UNION { ?req ledger:evidenceKind ?kind .
              OPTIONAL { VALUES (?kind ?pattern) { (kind:github-pull "^https://github\\.com/[^/]+/[^/]+/pull/[0-9]+$")
                                           (kind:github-actions-run "^https://github\\.com/[^/]+/[^/]+/actions/runs/[0-9]+(/job/[0-9]+)?$") } }
              BIND("evidence missing" AS ?why) }
      FILTER(
        (?why = "open" && NOT EXISTS { ?party ledger:status ledger:closed })
        # Closed, and not done: another reason, or none recorded at all.
        || (?why = "closed, not done" && EXISTS { ?party ledger:status ledger:closed }
            && NOT EXISTS { ?party ledger:closedReason ledger:done })
        # Closed done, and the standing close (no status event after it) carries no evidence of
        # this kind. A close with no status event has no evidence, so it lacks every kind.
        || (?why = "evidence missing"
            && EXISTS { ?party ledger:status ledger:closed ; ledger:closedReason ledger:done }
            && NOT EXISTS {
              ?close a ledger:StatusEvent ; ledger:onItem ?party ; ledger:status ledger:closed ;
                     ledger:eventSequence ?seq ; ledger:evidence ?e .
              FILTER NOT EXISTS {
                ?later a ledger:StatusEvent ; ledger:onItem ?party ; ledger:eventSequence ?after .
                FILTER(?after > ?seq)
              }
              FILTER(REGEX(STR(?e), ?pattern))
            }))
    } UNION {
      # Principal parties: no acknowledgment standing, or a kind none of them shows.
      ?req ledger:partyPrincipal ?party .
      { BIND("not acknowledged" AS ?why) }
      UNION { ?req ledger:evidenceKind ?kind .
              OPTIONAL { VALUES (?kind ?pattern) { (kind:github-pull "^https://github\\.com/[^/]+/[^/]+/pull/[0-9]+$")
                                           (kind:github-actions-run "^https://github\\.com/[^/]+/[^/]+/actions/runs/[0-9]+(/job/[0-9]+)?$") } }
              BIND("evidence missing" AS ?why) }
      FILTER(
        (?why = "not acknowledged" && NOT EXISTS {
          ?ack a ledger:Acknowledgment ; ledger:acknowledges ?req ; ledger:committer ?party .
          FILTER NOT EXISTS { ?w ledger:withdraws ?ack ; ledger:committer ?party }
        })
        || (?why = "evidence missing"
            && EXISTS {
              ?any a ledger:Acknowledgment ; ledger:acknowledges ?req ; ledger:committer ?party .
              FILTER NOT EXISTS { ?w0 ledger:withdraws ?any ; ledger:committer ?party }
            }
            && NOT EXISTS {
              ?ack a ledger:Acknowledgment ; ledger:acknowledges ?req ; ledger:committer ?party ;
                   ledger:evidence ?e .
              FILTER NOT EXISTS { ?w ledger:withdraws ?ack ; ledger:committer ?party }
              FILTER(REGEX(STR(?e), ?pattern))
            }))
    }
  }
}
ORDER BY ?req ?party ?kind
```

The two `VALUES` blocks are the host's registered kinds, bound by the ledger from its
configuration, never from the graph or the caller; `kind:` is
`urn:iki:ledger:evidence-kind:name:`. A kind the requirement names that the host does not register
finds no row in them, so `?pattern` stays unbound, `REGEX` is an error, the inner filter is
false, and the kind is reported missing: the query fails closed by construction. So does a
closed party with no recorded reason, and a `done` party whose close has no status event.

The empty answer means the condition holds. The build should keep this text in a `.rq` file, as
the doctor's checks are kept, and test it against the Rust evaluation it is built into.

- **An unregistered kind fails closed.** A requirement naming a kind that this host does not
  register has no pattern to match, so every party misses it, and the answer says why: `evidence
  kind urn:iki:ledger:evidence-kind:name:jenkins-run is not registered on this host`.
- **Only the condition's own graph is read.** Every party, link, label, close and acknowledgment
  it reads is in the item's ledger graph, so the check depends on nothing the graph's golden
  thread does not already cover (see "Caching").
- **Cost.** The check reads the condition's item, its links of one type, and each party's labels
  and status events. That is proportional to the parties, not to the ledger. A close's update
  today names its own item's status events so that the store's scoped copy stays that item's
  (ledger #3256); the check reads the parties' events too, so the build must name those as well,
  and the store's copy bound then limits how many parties one condition can have. The build
  measures that bound. The party set grows as items are linked, so it cannot be bounded at
  declaration; a close whose condition has more parties than one update can check is refused
  in words that say so and name the bound, and is never let through.
  **Built:** a condition-checked close copies 18 quads plus 10 for each item party (closed
  once, with two pieces of evidence) beyond what the same close copies without a condition,
  the same in a ledger of 300 unrelated items as in an empty one
  (`tests/close_condition_at_scale.rs`). Under the store's default bound of 250,000 quads that
  would be about 25,000 parties, but it is not the bound that binds. **The query-size bound
  binds first** (the second review of PR 175): the check lists the parties and their records in
  its own SPARQL text, about 934 bytes a party, and the store refuses any text over
  `MAX_SPARQL_BYTES` (1,048,576) before parsing it: measured in a release build
  (`the_party_ceiling_at_the_store_limit`, `tests/close_condition_query_bound.rs`), a close and
  `met` land with 1,100 parties and are refused at 1,110. And a checked close holds the store's
  write for longer than in proportion to its parties: 0.1 s to 0.4 s at 100, 0.6 s to 1.6 s at 200, 4.4 s to 6.2 s at 600 (two runs; the hub measured 6.1 s),
  and 7 s to 19 s from 1,000 on (`the_close_hold_by_parties`). So the ledger bounds the check
  itself, at 128 KiB by default (`condition::DEFAULT_QUERY_BYTES`): **a condition checks up to
  120 parties** (refused at 121, `the_party_ceiling_at_the_default_bound`), and a close at that
  holds the write for about half a second. A host may raise the bound with
  `SpaceConfig::condition_query_bytes`, up to the store's limit (about 1,100 parties), knowing
  every writer waits, and that past about 1,000 parties a raised bound meets the store's own
  query time budget (5 s): the read of `missing.rq` can be refused as the store's `OverBudget`,
  in the store's words. An acknowledgment reads the check before it writes, so one so refused
  wrote nothing; `met` and the close land (`the_acknowledgment_at_the_store_limit`). The ledger measures each check's text before sending it, and a close also
  its whole update against the store's limit: past either, the item's detail says `close condition: cannot be checked,
  because the 121 items linked to it and their records are more than one check holds within
  this host's bound of 131072 bytes of SPARQL; see …`, and the condition's faces, `met`, an
  acknowledgment and the close are refused in the ledger's own sentence (`Conflict`), never the
  store's `InvalidArgument` on `query`; declare, remove and the doctor still land. A host that
  wants a close's write held shorter lowers that bound. Past the copy bound the close is
  refused, with nothing written:
  `#12 was not closed: checking its close condition inside the close needs more than this
  host's bound of 2000 quads, because its parties and their records hold more than that.
  Nothing was written. Ask the host to raise that bound, or remove the condition under the write
  grant and check its parties by hand.` (`Conflict`), never the store's `InvalidArgument` on
  `content`.

## Close

`close reason=done` on an item with a close condition runs the missing query. When it answers
nothing, the close proceeds exactly as today. When it answers rows, the close is refused with
`Conflict` and nothing is written:

```text
#12 was not closed: its close condition is not met. Each dependent repository moves its pin: #15 is open; #14 is closed done without a CI run. The library's owner signs off: urn:iki:host:gonk:client:…4f1c has not acknowledged. Nothing was written. Read urn:iki:ledger:default:item:12:condition for what is missing, or send the close again with override= and the reason.
```

- **The update decides, not the read before it** (as ledger #2764 made a close's status the
  update's to decide). The missing query is a graph pattern, so the close's update carries it as
  a `FILTER NOT EXISTS` in its `WHERE`, beside the open-to-closed condition it already has. A
  party reopened, an acknowledgment withdrawn or a party item linked between the read and the
  write makes the update find a missing row, so it writes nothing. The close then answers the
  refusal from a fresh read. Under the store's write lock, a close and the change that would
  make it wrong cannot both land.
- **Only `done` is governed.** `wontfix`, `duplicate`, `superseded` and `audit-no-change` say the
  work was not done, so they close as today. The history line says which reason was used, so a
  verdict chosen to avoid the condition is visible. A host that wants every reason governed
  should say so, and the default is easy to change in the build.
- **A close already closed loses nothing**, as today: a close that finds the item closed joins
  its evidence to the close that stands, and checks no condition, since it changes no status.
- **A reopen keeps the condition.** Acknowledgments stay valid, because the requirement IRIs do
  not change. To ask every party again after a reopen, declare the condition again.
- **The ready condition is not checked at close.** It governs `next` and first claims, not the verdict.

### Override

A dispatcher may close over an unmet condition with `override=<reason>`: a nonempty reason in
words, up to the length a comment body takes. The close is admitted by the close grant, as every
close is, and records on its `ledger:StatusEvent`, in the same update:

- `ledger:overrodeCondition` the condition's IRI;
- `ledger:overrideReason` the reason; and
- `ledger:overrodeMissing` each party the missing query named, as an item IRI or principal IRI.

It answers `closed #12 done, overriding its close condition: 2 parties had not done their part
(#15 is open; urn:iki:host:gonk:client:…4f1c has not acknowledged). Reason: cli is retired, its pin will
not move.` The item's history names the override and its reason in words, and the doctor does
not report it.

- **An override on a condition that holds is refused**, since there is nothing to override and a
  recorded override would mislead a later reader.
- **`ledger:overridable false` forbids it.** The close is refused, and the refusal names the only
  way out: remove or declare again the condition under `write:{ledger}`, which is recorded as an
  edit, or wait for the missing parts. This is a property of the condition, decided by whoever
  declared it, and not a write shape, because a write shape fails open.
- **A write shape still sees the override**: the close's would-be graph gains the three triples,
  so a host can warn on every override, or refuse those without a reason pattern it requires.

## The resource: what is still missing

`urn:iki:ledger:{ledger}:item:{id}:condition` serves both conditions:

| verb | what it does | capability |
| --- | --- | --- |
| Source | each condition, each requirement, met or not, each party and what it still lacks, and the acknowledgments and closes that count | `read:{ledger}` |
| Sink | declare (`when=close` or `when=ready`, the Turtle as content), replacing any condition of that kind | `write:{ledger}` |
| Delete | remove (`when=close` or `when=ready`) | `write:{ledger}` |

and `urn:iki:ledger:{ledger}:item:{id}:condition:use:{use}:met` (Exists, `read:{ledger}`) answers
whether one holds, for a script that needs a yes or no.

The plain face answers first, then a line per requirement, then a line per party. Each status is
a word, and no sign stands alone:

```text
#12: close condition not met; 1 of 2 requirements met. No ready condition.
requirement 1, each dependent repository moves its pin: not met; 2 of 3 parties done, at least 3 needed.
  #14 Move web's pin: done, with a pull request and a CI run.
  #15 Move cli's pin: open.
  #16 Move docs' pin: closed done, but without a CI run.
requirement 2, the library's owner signs off: met.
  urn:iki:host:gonk:client:…4f1c: acknowledged at 2026-12-06T18:20:00.000Z, with a pull request.
```

The first line is the answer a dashboard needs. The JSON face carries the same as
`{"close": {"met": false, "overridable": true, "requirements": [{"label": …, "met": …,
"parties": [{"party": …, "status": "open" | "not-done" | "evidence-missing" | "not-acknowledged"
| "in-another-ledger" | "older-mirror" | "done", "missing_kinds": […], "by": […]}]}]}, "ready": null}`. The Turtle face is the
condition's triples and, for each missing row, a `ledger:Missing` node with `ledger:requirement`,
`ledger:party`, `ledger:why` and `ledger:evidenceKind`, so a dashboard can join it with a SPARQL
of its own.

The item's detail gains one labeled line per condition (`close condition: not met, 1 of 2
requirements; see …:item:12:condition`). Its JSON gains `"conditions": {"close": {"met": false},
"ready": null}`. Listings do not change: evaluating every row's condition on every page is the
cost the listing work of ledger #4722 to #4734 removed. A listing filter
(`items condition=unmet`) is a follow-up, to be measured first.

### Declaring and removing

- A declaration is refused, with nothing written, when the content does not satisfy
  `ledger:ConditionShape`. The refusal names the requirement, the term and what it accepts:
  `requirement 1 has both ledger:partyLink and ledger:partyPrincipal; give one`. A kind that is
  not registered is refused with the registered kinds named. A ready condition with
  `ledger:overridable` is refused. A closed item may carry a condition; its close has happened,
  so nothing checks it until a reopen.
- Declaring again replaces the condition in one update: the old node and its requirements are
  removed, so acknowledgments of the old requirements stop counting and stay as comments. The
  `EditEvent` records `editKind condition` either way.
- A party item's link or label can be removed by anyone holding `write:{ledger}`, and that
  shrinks the party set. `ledger:minParties` is what stops a set emptied that way from holding
  vacuously, and each such edit is in the item's history. A condition whose set is empty and
  whose minimum is 1, the default, does not hold.

## Waiting or stuck as things stand

The close-condition read classifies each row without storing anything. An open party, a
principal who has not acknowledged, or a principal with registered evidence still missing is
waiting. A closed party without a done close or its required evidence, a principal whose
withdrawal left no acknowledgment standing, an unregistered kind reported missing, or an
unreadable close in another ledger needs a person. A shortage of parties is waiting while
an existing party in that requirement is waiting, and needs a person otherwise. A stale
list during a racing read is waiting, not stuck.

The condition is met with no missing rows, stuck with only rows that need a person, and
waiting otherwise. The plain, JSON and Turtle faces and the read-granted `…:stuck` Exists
say which. The doctor checks open items and offers a remedy. The inventory counts the same
open items using one query per readable graph, not per condition. That query reuses the same
missing pattern without the write-scoping lists, which it does not need in one read snapshot.
Neither close enforcement nor `next` changes. A stuck condition can change after a reopen,
a new party, a new acknowledgment, or a change to the declaration or host configuration.

## Ready

With `ledger:readyWhen`, `next` adds one exclusion to the ready set, beside blocked, deferred,
claimed and awaiting, and the inventory's ready count (`ledger:readyCount`) agrees with it.
Whether `items without=blocked` should also leave such an item out is a build decision; this
note recommends no, since an unmet condition is not a `blocks` edge, and the listing would pay
the evaluation on every page:

```text
  not #12: waiting on its ready condition: the library's owner signs off: urn:iki:host:gonk:client:…4f1c has not acknowledged
```

JSON names it `why: "ready-condition"`, with the first missing row. Only items that carry a
ready condition are checked, in one query over all of them (the template with `?item` unbound),
not one query per item. A first claim or takeover checks only its own item's ready condition
inside its update. It refuses an unmet condition with `Conflict` and names what is missing.
The existing holder can renew even after readiness changes. Any caller with the claim grant may
send `early=true`. The claim event records `ledger:claimedEarly true` only when the claim bypasses
an unmet ready condition. The override does not bypass any other claim rule.

- **It composes with `blocks`.** `blocks` stays the edge for "this cannot start until that is
  closed". A ready condition is for what `blocks` cannot say: evidence of a kind, a principal's
  approval, or a set chosen by label that grows as items are filed.
- **Cycles.** A ready condition can deadlock as a `blocks` cycle can: `#12` waits on `#15`'s
  close and `#15` is blocked by `#12`. `next` already walks the open subgraph for `blocks`
  cycles. The build adds condition edges (from an item to each item party of its ready
  condition) to that walk, and refuses with the cycle named, as it does now.
- **The doctor** gains three checks, each with a remedy line: `condition-closed-unmet`, an item
  closed `done` whose close condition does not hold and records no override (only a write around
  the ledger, or a host that has not upgraded, leaves one); `condition-unknown-kind`, a condition
  naming a kind this host does not register; and `condition-empty`, a requirement whose party
  set is empty.

### Caching

Every fact the check reads is in the item's ledger graph: links, labels, status events and
acknowledgments. Every write to that graph cuts its golden thread, which is what keeps
`next`, `stalled`, `counts`, the doctor and `wait` cacheable (ledger #4762). A condition adds no
dependency on the clock and none on another graph, so `next` stays cacheable as it is now.

The ready-condition read adds no thread to a `next` read. Broad store update and load
threads still invalidate graph-confined reads, since either can change any ledger graph.

Which thread that is, so the claim can be checked: it is a golden thread (a name someone
declares), not a dependency (what the kernel records). `ikigai-store` declares it:
`graph_thread(graph)` in `src/endpoints.rs` (0.7.2) builds one name per graph from
`GRAPH_UPDATE_THREAD` (`urn:iki:store:graph-update`), and the scoped write door cuts it by a
sub-request to that name after each write to the graph (`announce_graph_write`). A cached read
confined to named graphs attaches `graph_thread` for each graph in place of
`GRAPH_UPDATE_THREAD`; the ledger's own use is `ikigai_store::graph_thread(graph)` in
`src/text_index.rs`. What the kernel then records as the read's dependencies is those threads
and nothing else, and the test that keeps `next` cached until a write (see "Tests the build
needs") also asserts that a condition's reads add none.
Evidence kinds are host configuration fixed at boot, like policies. The build must measure
`next` with conditions on the `next_benchmark` load before it ships, because the ready set is
computed over every open item.

## Across ledgers (step 3, ledger #5136)

An item party in another ledger, such as a child linked by a cross-ledger `parent`, is
reflected in this ledger only by a `ledger:Mirror` that carries `ledger:subjectOpen` and no
close reason or evidence. The first build counts such a party as missing, with the reason in
words (`in the ledger cli; its close evidence is not mirrored here`), and so fails closed. A
dispatcher can override, with that reason recorded. The third step extends the mirror with the
subject's standing close reason and its evidence IRIs (written by the same versioned mirror
write, `ledger:mirrorVersion`), and the missing query then reads the mirror. As built (0.27.9):
the shape is told by a separate `ledger:mirrorFormat 2`, since `mirrorVersion` is the
subject's event count and the compare-and-set; the facts are `ledger:subjectClosedReason` and
`ledger:subjectEvidence`; a mirror without the format is a party missing as
`mirror from an older release`, whose words name the refresh. A `related` edge into another
ledger has no mirror and stays missing as `in another ledger`. A reader of this ledger sees a
linked party's close reason and evidence IRIs, and nothing else of it. A principal party
acknowledges in the condition's ledger, so it needs that ledger's comment grant and no other.

## Capabilities

| action | grant | why that one |
| --- | --- | --- |
| read a condition, `…:condition`, `…:condition:use:{use}:met` | `read:{ledger}` | It is the item's own state. |
| declare, replace or remove a condition | `write:{ledger}` | It changes what close and `next` do, like a link or a label. A worker cannot declare one, so it cannot excuse itself. |
| acknowledge, withdraw | `comment:{ledger}` or `write:{ledger}`, with a principal, and listed as a party | A worker holds the comment grant. The ledger checks who it is; the grant only lets it speak. |
| close over an unmet condition | `close:{ledger}` or `write:{ledger}` with `override=` | The dispatcher is the closer. The override is recorded, and the condition can forbid it. |
| read an evidence kind | any `read:*` | Host configuration, as policies and lifecycles are. |

Every row also needs the store's per-graph grant for the ledger's graph, as today. `acknowledgment`
becomes a reserved ledger name, as `note` and `sessions` did.

## Refusals and answers, in words

Each follows ACCESSIBILITY.md: one sentence, or a few, that name the item, the requirement by its
label, the parties and what each lacks, say that nothing was written, and give the remedy.
Statuses are words, and a party principal is its full IRI, which is cumbersome when read aloud,
as the existing notes on IRIs say.

| case | answer |
| --- | --- |
| close, condition not met | `#12 was not closed: its close condition is not met. {requirement}: {party}: {what is missing}; … Nothing was written. Read {condition IRI} for what is missing, or send the close again with override= and the reason.` (`Conflict`) |
| close, not met and not overridable | `#12 was not closed: its close condition is not met, and it does not allow an override. {…} Nothing was written. Wait for the missing parts, or remove the condition under the write grant.` (`Conflict`) |
| override on a condition that holds | `#12's close condition is met, so there is nothing to override; send the close without override=. Nothing was written.` (`InvalidArgument` on `override`) |
| override with an empty reason | `override= needs a reason in words, which the close records; nothing was written.` (`InvalidArgument`) |
| acknowledgment from a principal not listed | `#12's requirement "the library's owner signs off" lists urn:iki:host:gonk:client:…4f1c as its party, not urn:iki:host:gonk:client:…9a0b, so the acknowledgment was not recorded.` (`Denied`) |
| acknowledgment without a principal | `this capability carries no principal, so an acknowledgment could not say who made it; nothing was written.` (`Denied`) |
| acknowledgment on an item-party requirement | `#12's requirement "each dependent repository moves its pin" is met by closing each party item done with its evidence, not by an acknowledgment; nothing was written.` (`InvalidArgument` on `requirement`) |
| acknowledgment, unknown requirement | `#12's close condition has requirements 1 and 2, not 3; nothing was written.` (`InvalidArgument`) |
| withdraw someone else's | `{ack IRI} was made by urn:iki:host:gonk:client:…, and only its maker may withdraw it; nothing was written.` (`Denied`) |
| acknowledgment answer, partial | `acknowledged #12 for "{label}" as {principal}: still missing a CI run` |
| declaration fails the shape | `requirement 1 has both ledger:partyLink and ledger:partyPrincipal; give one. Nothing was written.` (`InvalidArgument` on `content`) |
| declaration, unknown kind | `requirement 1 names the evidence kind urn:iki:ledger:evidence-kind:name:jenkins-run, which this host does not register; it registers github-pull, github-commit and github-actions-run. Nothing was written.` (`InvalidArgument`) |

## Tests the build needs

Turn `tests/close_condition_gap.rs` around: with a close condition declared, the first test's
close is refused, naming `#3` as open and `#2` as closed without its evidence. Its last two
tests already run this note's missing query, read out of this file, against a real store with a
condition written in the proposed vocabulary by hand: it names too few parties, an open party,
a party closed but not done, a kind not shown, a kind no host registers, and a principal who
withdrew, ignores a withdrawal by anyone but the maker, follows a reopen to the standing close,
and answers nothing for a condition that holds. The build moves the query into a `.rq` file and
points those tests at it. Then:

- **Declaring**: every row of `ConditionShape` accepted and refused, by the ledger and by
  `ikigai-shacl` on the same corpus, with both required to agree; unregistered kinds; a ready
  condition with `overridable`; replacement mints new requirement IRIs; `write:{ledger}` needed,
  and the worker grant `Denied`; the `EditEvent`.
- **Item parties**: `parent`, `related` (both directions) and `blocks`; a label filter; a party
  filed after the declaration joins; a party reopened stops counting; a standing close is the
  latest by `eventSequence`, so close, reopen and close without evidence does not count;
  `minParties` with an empty and a short set; `wontfix` on a party.
- **Principal parties**: an acknowledgment counts for its committer, never for `author=`;
  principal-less, unlisted and wrong-requirement acknowledgments refused; kinds joined across
  acknowledgments; withdrawal by the maker, and refused for anyone else; acknowledgments of a
  replaced declaration stop counting; `key=`, `idempotency-key=` and `epoch=` behave as on a
  comment.
- **Close**: refused with nothing written, each missing case named; a race in which a party is
  reopened between the read and the update (forced, as `tests/close_race.rs` forces a close
  race) writes nothing; `override=` records its three facts and is shown in history; override
  refused when not overridable, when the condition holds and when the reason is empty; reasons
  other than `done` close freely; a close of a closed item joins evidence without a check.
- **Ready**: `next` excludes and says why, in plain and JSON; the inventory's ready count
  agrees with `next`; a
  condition cycle is refused with the cycle named; `next` stays cached until a write
  (`tests/listing_cache.rs`'s style); a measurement on the `next_benchmark` load.
- **The resource**: each face byte for byte, the `met` Exists, the read grant.
- **The template**: the `.rq` file run through `graph-select` answers the same rows as the
  endpoint, over a randomized corpus.
- **Doctor**: the three new checks, each with its remedy.
- **Faces**: `tests/faces.rs` passes unchanged for an item without a condition.

## Upgrade notes

- **Additive.** An item without a condition behaves exactly as today on every face, and no
  existing record is migrated. The JSON item gains `conditions` (`null` for both when absent);
  a reader that ignores it sees what it saw.
- **Every host writing a ledger must upgrade before the first condition is declared there.** A
  host on an earlier version ignores `ledger:closeWhen` and closes over it. A host cannot tell
  that another writer is older: the store records no writer version, and nothing in a ledger's
  graph says which release wrote a triple. The note does not claim a check the ledger cannot
  make. The operator confirms every writer by hand before declaring, and the release notes say
  this first. The declaring write names the risk in its answer: `declared a close condition on
  #12; a host older than 0.27.6 writing this ledger will close it without checking`. After the
  fact, the doctor's `condition-closed-unmet` lists each item closed while its condition did not
  hold, with the remedy line: `#12 closed with its condition unmet: still missing a CI run from
  acme/web. A writer older than 0.27.6 is the likely cause: upgrade every host that writes this
  ledger, then reopen #12 or record the missing acknowledgment.` A close that carries an
  override is not listed, since its reason is its record.
- **New reserved ledger name**: `acknowledgment`. Today a ledger named after a reserved word is silently
  unreachable through the short forms (README, `wait` and `offers`). This release does not
  repeat that. A store that holds a ledger named `acknowledgment` makes the host refuse to start, in
  words that name the ledger and the remedy: `the ledger "acknowledgment" has the name of the
  new acknowledgment resource urn:iki:ledger:acknowledgment, so it cannot be served under that
  name. Rename
  it before upgrading: see the release notes. Nothing was changed.` (Built as
  `ikigai_ledger::condition::preflight`, which a host calls at boot; no host calls it yet. The
  doctor does not report it: a ledger's doctor reads only its own graph, and cannot list
  another's.) It is never served under the Sink's name. The rename is not a graph move: every IRI in
  the ledger embeds its name (`urn:iki:ledger:acknowledgment:item:…`), so the build ships the rewrite as a
  documented SPARQL update in the release notes, run on the old release against a backup, which
  moves the graph and rewrites each IRI to the new name. The build must test it on a store with
  items, links, claims and sessions.
- **Vocabulary**: new terms only, and `ledger:evidence`'s comment widens to acknowledgments.
  `owl:versionInfo` moves with the crate, and `ns-drift` will want the published document
  deployed.
- **Write shapes**: a close's would-be graph gains the override triples when an override is
  sent. Shapes on `ledger:StatusEvent` that use `sh:closed` must add those terms to
  `sh:ignoredProperties`.
- **Version**: a patch release, 0.27.6, as ledger #4825 decided: the change is additive.

## Alternatives considered

- **Keep the condition in the dispatcher script** (today). The script and the item drift, a
  second dispatcher does not know the rule, and a dashboard cannot ask what is missing.
- **Store a SPARQL `ASK` on the item.** It is the most expressive choice and the worst one. It
  runs a caller's query under the store's write lock, at a cost nobody bounded. It cannot say
  what is missing in words, so a refusal cannot name the remedy. It cannot be checked by SHACL
  before it is stored. Its cache dependencies are whatever it reads. A fixed template over
  declared data answers the same cases this item names, and stays auditable because the
  template is published.
- **A write shape on `close`.** Reproduced above: it sees only the would-be event, the subset
  validator cannot walk to the children, and it fails open. SHACL-SPARQL (`sh:sparql`) could
  read further only if the validator were given the store, and it would still run out of process
  and fail open. SHACL stays where it serves: the published shape of a declaration.
- **Only `blocks` edges, for readiness.** They already say "closed", but not "closed with a CI
  run", not "approved by this principal", and not "every item with this label, including ones
  not filed yet".
- **Acknowledgments as links or as labels.** A label (`ack:web`) needs the write grant, which a
  worker lacks, and records no evidence. A link has no body and no evidence. A comment kind is
  append-only, attributed and already on every face, as the dispatch note found.
- **Acknowledgments as their own resource, outside comments.** That is a second record of the
  item's conversation that can disagree with the first. The dispatch note design rejected this
  for the same reason.

## Recommendation

Build it, in three steps, each its own item and pull request:

1. **The close condition, in one ledger.** The vocabulary, `item:{id}:condition` (Source, Sink,
   Delete, and the `met` Exists), `acknowledgment`, the shipped evidence kinds, the check inside the close's
   update, `override=` and `overridable`, the doctor's three checks, and the published template.
   This removes the hand check from the dispatcher script for the release cascade, whose party
   items all live in one ledger today.
2. **The ready condition.** `readyWhen` in `next` and the inventory's ready count, with cycle
   naming, and the benchmark gate. It answers the readiness item with the same language and the same
   resource, so that item can be closed as a duplicate of this step once it ships. Its body is
   one evaluation path, not a second design.
3. **Across ledgers.** The mirror carries the subject's standing close reason and evidence, and
   the missing query reads it.

### Open questions for the build

- Whether `wontfix` on the governed item should also be governed. The default here is no.
- Whether a principal party may name a collective principal (a team) that several workers act
  as. That works today if the host's door mints one principal for the team; nothing here needs
  to change for it.
- Whether the shipped kinds should be registered by default, or only offered for a host to
  register. The default here is offered, as the policies are registered by `space_with_policies`.
- **The version.** Decided by ledger #4825: a patch, 0.27.6. Reading one had been a minor,
  because the reserved name can make an existing store refuse to start. Reading two: everything else in the note is additive, so a
  patch would do without requiring consumers to move their 0.x pins. Ledger #4825 took that path.
- **Where the declaration's rules live.** They exist twice: as `ledger:ConditionShape` and
  again in Rust, held together by an agreement test. The alternative is one check, through the
  SHACL validator in the process, that refuses the declaration when the shape cannot be loaded.
  That removes the second copy and the test, at the cost of tying a declaration to the
  validator's availability. Not decided here.
- **The Sink's name.** Decided by ledger #4825: `acknowledgment`, the class's own word.
- **Which item "the readiness item" is.** This note cannot give a number. Its title is "hold
  until a condition holds": a declared readiness condition on an item.
