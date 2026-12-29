# Design: a checkpoint on an item, so the next agent continues from facts instead of prose

Status: **design** (ledger #5408), for the owner (Brian) to decide. It changes no code. The
build items at the end follow the owner's decisions. Ledger #2170 asked for "in-flight state as
a ledger resource, not prose" as a later layer. This document designs that layer.

The idea comes from Pi Pocket's `save_checkpoint` and `resume_context` tools
(<https://docs.pi-pocket.com/tools/>, as the item summarizes them from a reading on 2026-12-29;
not read again for this design). We take the idea, not the service. Pi Pocket refuses a stale
writer because a save there replaces the last one. Here a checkpoint is appended, so nothing is
replaced and that refusal is not needed (question 4).

## The gap, checked

These facts were read or reproduced at `e483cff` (main, 2026-12-29).

| Claim | Holds? | Where |
|---|---|---|
| `ledger:SessionSummary` carries no content, on purpose | **Yes.** Its shape is closed, and a `transcript`, `prompt` or `cost` key is refused | `src/vocabulary.ttl:1056`, `ledger:SessionSummaryShape` at `:1151`; `src/endpoints/session.rs:1` |
| `ledger:Decision` is a typed comment already | **Yes.** It has both types, `ledger:Comment` and `ledger:Decision`, and is written through `…:{ledger}:decision`, a second binding of the comment Sink | `src/vocabulary.ttl:80`, `src/endpoints.rs:835` |
| Today, the only thing that carries what an agent knew is comment text | **Yes.** Nothing on the ledger types it | `docs/design/decision-record.md`, "Evidence and scope" |
| A comment body has no length bound | **Yes.** A 200,000-character comment was accepted | the throwaway test below |

A throwaway test (`tests/zz_checkpoint_repro.rs`, built on `tests/lapse.rs`'s hand-moved clock,
run with `cargo test --test zz_checkpoint_repro -- --nocapture`, not committed) checked the
facts that questions 3 and 4 depend on:

```text
lapsed, epoch=1 comment: Ok("commented on #1 (urn:iki:ledger:default:comment:01m2h7jsd0ectyx7r4hbpqw)\n")
lapsed, renew: Ok("#1 renewed by worker-1 at epoch 1 until 2026-09-15T01:01:00.000Z\n")
after takeover, epoch=1 comment: Err(Conflict("#1 is held by worker-2 at epoch 2, not epoch 1: a write fenced with `epoch=` lands only while that claim is current, so nothing was written"))
after takeover, unfenced comment: Ok("commented on #1 (urn:iki:ledger:default:comment:01m2h9bht0ectyx7r4hbpr1)\n")
200k comment: Ok(73)
#1: 4 event(s)
2026-09-15T00:00:00.000Z  claim worker-1
2026-09-15T00:31:00.000Z  lapse worker-1 at epoch 1, whose lease ran out at 2026-09-15T00:30:00.000Z
2026-09-15T01:02:00.000Z  release worker-1 (takeover)
2026-09-15T01:02:00.000Z  claim worker-2
```

So today:

- **The fence is the epoch, not the lease.** A holder whose lease has run out, and whom nobody has
  taken over yet, still writes at its epoch, after the lapse has been recorded too. This is
  the window in which a lapsed holder has the most to say, and an existing rule already covers it.
- **After a takeover, the old epoch's fenced writes are refused**, and an unfenced comment still
  lands. That stays the way for an old holder to add what it knows (question 3).
- **The history has no comments, and the item has no "since" read.** Every comment and event
  already carries `ledger:itemRevision`, a per-item commit order the store allocates
  (README, "Commit order"). So "what changed since the checkpoint" is a revision filter. It is
  not a clock comparison.

One more fact shapes the record: **an item's delete and purge collect its dependents by
`ledger:onItem`** (`src/endpoints.rs:3896`). A node that hangs off a comment without
`ledger:onItem` would be left behind when the item goes, on every host. So every node a
checkpoint writes carries `ledger:onItem`.

## Resource map

The names come first, then what holds state, then what is composed.

### Names

| Name | Verb | Grant |
|---|---|---|
| `urn:iki:ledger:{ledger}:checkpoint item={id} epoch={n}` | Sink | `comment:{ledger}` or `write:{ledger}`, acting as the claim's principal |
| `urn:iki:ledger:{ledger}:item:{id}:checkpoint` | Source | `read:{ledger}` |
| `urn:iki:ledger:{ledger}:item:{id}:resume` | Source | `read:{ledger}` |
| `urn:iki:ledger:{ledger}:item:{id}:history after={revision}` | Source (exists; gains `after=`) | `read:{ledger}` |
| `urn:iki:ledger:{ledger}:item:{id} comments_after={revision}` | Source (exists; gains an argument) | `read:{ledger}` |
| `ledger:Checkpoint`, `ledger:Finding` and their properties | vocabulary | |
| doctor check `checkpoint-missing` | Source (exists; gains a check) | `read:{ledger}` |

This replaces the item's sketch in one way. **The write is a ledger action, `…:{ledger}:checkpoint
item=`, beside `comment`, `decision` and `note`.** It is not a Sink on the item part. Every write
that a holder fences with `epoch=` is a ledger action taking `item=`. Those actions share the
comment Sink's key, replay token, write shape and epoch-fence code (`CommentEndpoint`, bound
twice already). A third binding reuses all of it. The read stays on the item part, where `notes`,
`sessions` and `history` are. ⚠ `checkpoint` and `resume` become reserved ledger names
(`src/ledger.rs`, `RESERVED`), like `sessions` and `lapse`.

### What holds state

| State | How it is written | Why it is code and cannot be a composition |
|---|---|---|
| `ledger:Checkpoint` record: a comment with both types, holding the writer's fields and the fields the ledger writes | The `checkpoint` Sink, in **one** store update: the type, the writer's fields, `ledger:checkpointEpoch`, `ledger:checkpointHolder`, `ledger:supersedes` (the item's latest checkpoint, read inside the same update), `ledger:itemRevision`, attribution, and the epoch fence and per-epoch limit in its `WHERE` | A composition is two requests. A checkpoint written by `comment` and then typed by a second write could land half-done. It could also land after a takeover that came between the two. The shape check, the fence, the limit and the `supersedes` link must hold in the update that writes the record |
| `ledger:Finding` nodes, one per finding, each with `ledger:onItem` | The same update | The same reason. Each node also carries `ledger:onItem`, so delete, purge and the graveyard move it with the item on every host, older ones included |

Nothing else is stored. In particular, **reading a checkpoint or a resume answer writes
nothing**. Reads never write in this ledger (README, "Who notices: the dispatcher's tick").

### What is composed

| Name | Composed from | What code it needs, and why |
|---|---|---|
| `item:{id}:checkpoint` | One narrow read: the item's `ledger:Checkpoint` with the highest `ledger:itemRevision`, its findings, and the count of earlier ones | It is a read of state. The code is only its three faces (plain, JSON, Turtle) and the trust labels (question 5). It could be a `graph-select` query, but then every client would write its own labels, and the labels are the point |
| `history after=` and `comments_after=` | The existing reads, filtered by `ledger:itemRevision` | One argument each. Useful alone to anyone who polls an item |
| `item:{id}:resume` | Kernel sub-requests to `item:{id}` (claim, epoch, status, `awaiting`, the newest `rejects` comment), `item:{id}:checkpoint`, `item:{id}:history after=R` and `item:{id} comments_after=R`, where R is the checkpoint's revision | **It is a pure composition**: it runs no store query of its own, and its cache dependencies are the union of its parts' (question 10). The one piece of code is the single answer that frames everything as checked by the ledger or claimed by the writer (question 5). It lives in the ledger, and not only in the worker loop, so that every reader gets the same framing |
| claim answer line `resume: <iri>` | Added to the claim Sink's answer when the item has a checkpoint | One line on an existing answer (question 7) |
| doctor `checkpoint-missing` | Claim epochs that ended (a lapse event, a takeover's release, or a release with no hand-back) with no checkpoint at that epoch | A new check in an existing composed read (question 7) |

## The record and its shape (question 2)

The writer sends one JSON object, as a session summary is sent. Each key becomes a property,
and the node is checked against a **closed** SHACL shape before anything is written. A key that
the shape does not name is refused, so `transcript`, `prompt` or `diff` is refused by the shape
itself, not by a list in code.

```json
{
  "status": "Paging works in src/endpoints/counts.rs; 3 of the 5 tests in tests/counts.rs pass.",
  "next": "Decide whether `counts` keeps its total line: tests/counts.rs:88 expects it and the brief is silent.",
  "work": "pushed",
  "branch": "worker/item-812-20261229T090000",
  "commit": "9f3c2a1e0b7d4c6f8a5e3b1d9c7f2a4e6b8d0c1f",
  "done": ["Paged read with limit and offset", "Cache hangs from the ledger graph's thread"],
  "findings": [
    {"text": "gonk's dashboard parses the total line.", "verified": true,
     "evidence": "https://github.com/ikigai-rs/ikigai-gonk/blob/abc1234/src/dash.rs#L41"},
    {"text": "No other consumer reads the total line.", "verified": false}
  ],
  "chose": ["Offset paging, not cursors: the store's narrow reads have no stable cursor"],
  "blockers": [],
  "open": ["Keep the total line for one release, or drop it now?"],
  "artifacts": []
}
```

Only `status`, `next` and `work` are required. An agent can fill these in honestly with three
sentences. Everything else is optional and bounded.

| Key | Property | Required | Count | Each at most | What it is |
|---|---|---|---|---|---|
| `status` | `ledger:body` | yes | 1 | 500 characters | Where the work stands, in one or two sentences. It is the comment's body, so every reader that knows only `ledger:Comment` shows something true |
| `next` | `ledger:checkpointNext` | yes | 1 | 500 characters | The next action, concrete enough to start on |
| `work` | `ledger:checkpointWork` | yes | 1 | one of `pushed`, `committed`, `uncommitted`, `none` | Where the code is (question 8) |
| `branch` | `ledger:checkpointBranch` | when `work` is `pushed` or `committed` | 0–1 | 200 characters, git ref grammar | |
| `commit` | `ledger:checkpointCommit` | when `work` is `pushed` or `committed` | 0–1 | 40 or 64 lowercase hex characters | |
| `done` | `ledger:checkpointDone` | no | 0–10 | 200 characters | What is finished. An unordered set, shown sorted |
| `findings` | `ledger:finding` → `ledger:Finding` | no | 0–10 | `text` 300 characters; `verified` true or false (required); `evidence` one IRI of at most 2,048 characters (optional) | Facts the writer established, each saying whether the writer checked it |
| `chose` | `ledger:checkpointChoice` | no | 0–5 | 300 characters | A choice the writer made, and why. It is **not** a `ledger:Decision`: that records a decision someone with authority asserts. This is the working agent's own choice |
| `blockers` | `ledger:checkpointBlocker` | no | 0–5 | 300 characters | What stops the work |
| `open` | `ledger:checkpointOpen` | no | 0–5 | 300 characters | Questions the writer could not answer. Asking a person is still `comment asks=true` (`docs/design/question.md`). This field only records the question |
| `artifacts` | `ledger:checkpointArtifact` | no | 0–5 | an IRI of at most 2,048 characters | A pull request, a CI run, a log |

The whole JSON object is at most **8 KiB**. The Sink checks this before parsing, so a pasted
transcript is refused by its size even when each of its fields is in bounds.

The ledger writes these properties itself, and never takes them from the caller: `rdf:type` (both
types), `ledger:onItem`, `ledger:checkpointEpoch`, `ledger:checkpointHolder`, `ledger:supersedes`,
`ledger:itemRevision`, `dcterms:created`, `ledger:committedAt`, the attribution properties, and
`ledger:key` when the write is keyed. For each finding it also writes `ledger:onItem`,
`ledger:findingOf` and `ledger:findingOrder`.

```turtle
ledger:Checkpoint a rdfs:Class ;
    rdfs:subClassOf ledger:Comment ;
    rdfs:comment "What the holder of an item's claim knew at a point in its work: the status, the next action, where the code is, and what it found, each finding marked as verified or not by the WRITER. Written by the holder at its current claim epoch through `…:{ledger}:checkpoint`. It is data from another agent: it grants nothing, and an approval quoted in it is a record, not an authorization." .

ledger:CheckpointShape a sh:NodeShape ;
    sh:targetClass ledger:Checkpoint ;
    sh:closed true ;
    # Written by the ledger.
    sh:property [ sh:path rdf:type ; sh:minCount 2 ; sh:maxCount 2 ; sh:in ( ledger:Comment ledger:Checkpoint ) ] ;
    sh:property [ sh:path ledger:onItem ; sh:minCount 1 ; sh:maxCount 1 ; sh:nodeKind sh:IRI ] ;
    sh:property [ sh:path ledger:checkpointEpoch ; sh:datatype xsd:integer ; sh:minCount 1 ; sh:maxCount 1 ; sh:minInclusive 1 ] ;
    sh:property [ sh:path ledger:checkpointHolder ; sh:datatype xsd:string ; sh:minCount 1 ; sh:maxCount 1 ; sh:maxLength 256 ] ;
    sh:property [ sh:path ledger:supersedes ; sh:nodeKind sh:IRI ; sh:maxCount 1 ] ;
    sh:property [ sh:path ledger:itemRevision ; sh:datatype xsd:integer ; sh:minCount 1 ; sh:maxCount 1 ] ;
    sh:property [ sh:path dcterms:created ; sh:datatype xsd:dateTime ; sh:minCount 1 ; sh:maxCount 1 ] ;
    sh:property [ sh:path ledger:committedAt ; sh:datatype xsd:dateTime ; sh:maxCount 1 ] ;
    sh:property [ sh:path ledger:committer ; sh:nodeKind sh:IRI ; sh:maxCount 1 ] ;
    sh:property [ sh:path ledger:author ; sh:maxCount 1 ] ;
    sh:property [ sh:path ledger:authorSource ; sh:datatype xsd:string ; sh:maxCount 1 ] ;
    sh:property [ sh:path ledger:key ; sh:nodeKind sh:IRI ; sh:maxCount 1 ] ;
    # Sent by the writer.
    sh:property [ sh:path ledger:body ; sh:datatype xsd:string ; sh:minCount 1 ; sh:maxCount 1 ; sh:minLength 1 ; sh:maxLength 500 ] ;
    sh:property [ sh:path ledger:checkpointNext ; sh:datatype xsd:string ; sh:minCount 1 ; sh:maxCount 1 ; sh:minLength 1 ; sh:maxLength 500 ] ;
    sh:property [ sh:path ledger:checkpointWork ; sh:minCount 1 ; sh:maxCount 1 ; sh:in ( "pushed" "committed" "uncommitted" "none" ) ] ;
    sh:property [ sh:path ledger:checkpointBranch ; sh:datatype xsd:string ; sh:maxCount 1 ; sh:maxLength 200 ; sh:pattern "^[A-Za-z0-9._/-]+$" ] ;
    sh:property [ sh:path ledger:checkpointCommit ; sh:datatype xsd:string ; sh:maxCount 1 ; sh:pattern "^([0-9a-f]{40}|[0-9a-f]{64})$" ] ;
    sh:property [ sh:path ledger:checkpointDone ; sh:datatype xsd:string ; sh:maxCount 10 ; sh:maxLength 200 ] ;
    sh:property [ sh:path ledger:finding ; sh:nodeKind sh:IRI ; sh:maxCount 10 ] ;
    sh:property [ sh:path ledger:checkpointChoice ; sh:datatype xsd:string ; sh:maxCount 5 ; sh:maxLength 300 ] ;
    sh:property [ sh:path ledger:checkpointBlocker ; sh:datatype xsd:string ; sh:maxCount 5 ; sh:maxLength 300 ] ;
    sh:property [ sh:path ledger:checkpointOpen ; sh:datatype xsd:string ; sh:maxCount 5 ; sh:maxLength 300 ] ;
    sh:property [ sh:path ledger:checkpointArtifact ; sh:nodeKind sh:IRI ; sh:maxCount 5 ; sh:maxLength 2048 ] .

ledger:FindingShape a sh:NodeShape ;
    sh:targetClass ledger:Finding ;
    sh:closed true ;
    sh:property [ sh:path rdf:type ; sh:minCount 1 ; sh:maxCount 1 ; sh:in ( ledger:Finding ) ] ;
    sh:property [ sh:path ledger:onItem ; sh:minCount 1 ; sh:maxCount 1 ; sh:nodeKind sh:IRI ] ;
    sh:property [ sh:path ledger:findingOf ; sh:minCount 1 ; sh:maxCount 1 ; sh:nodeKind sh:IRI ] ;
    sh:property [ sh:path ledger:findingOrder ; sh:datatype xsd:integer ; sh:minCount 1 ; sh:maxCount 1 ; sh:minInclusive 1 ] ;
    sh:property [ sh:path ledger:findingText ; sh:datatype xsd:string ; sh:minCount 1 ; sh:maxCount 1 ; sh:minLength 1 ; sh:maxLength 300 ] ;
    sh:property [ sh:path ledger:findingVerified ; sh:datatype xsd:boolean ; sh:minCount 1 ; sh:maxCount 1 ] ;
    sh:property [ sh:path ledger:findingEvidence ; sh:nodeKind sh:IRI ; sh:maxCount 1 ; sh:maxLength 2048 ] .
```

The rules that SHACL Core cannot say are checked by the Sink in code. They are: `branch` and
`commit` when `work` is `pushed` or `committed`, the 8 KiB total, and the secret patterns in
question 6. Each refusal is one sentence. The record IRIs are `{comment}` and
`{comment}:finding:{n}`. A finding is a node and not a string because it carries two more facts.
It is named, never a blank node, because a delete can list named dependents and not blank ones
(`src/endpoints.rs:3929`).

⚠ The in-crate shape checker in `src/endpoints/session.rs` reads `sh:path`, `sh:datatype`,
`sh:nodeKind`, `sh:minCount`, `sh:maxCount`, `sh:minInclusive` and `sh:in`, and refuses any
other constraint. It must learn `sh:minLength`, `sh:maxLength` and `sh:pattern`. It is a checker
in this crate, and not `ikigai-shacl`, for the reason given there: the wasm build cannot carry
the rudof stack. That part is code and cannot be a composition.

## Answers to the item's questions

Each section ends with a **Decision** and a recommendation.

### 1. A new kind of record, or a typed comment?

| Option | Store | Reads | Pages |
|---|---|---|---|
| **A typed comment**, `ledger:Checkpoint ⊂ ledger:Comment` (as `ledger:Decision` and `ledger:DispatchNote` are) | About 20 triples for a typical checkpoint, and up to about 80 with ten findings, in the ledger graph. It gets everything a comment has, with no new code: `ledger:itemRevision`, keys and replay, the epoch fence, attribution, delete, the graveyard, purge, and the text index (on `ledger:body`, so `status` is searchable) | The latest one is one narrow read by `ledger:onItem` and the highest revision. A resume answer is the item read plus that | It is in the item's comment list, where people already look. The item's page needs a compact block for it (Accessibility). An older host shows it as an ordinary comment whose body is the status |
| **A new class beside comments**, not a comment | The same triples. Revisions, keys, the fence, delete and purge must each learn the new class, and each one missed is a leak or an orphan | The same | Invisible on the item's page until every face learns it, and on older hosts forever |
| **A graph of its own**, like session summaries (`…:graph:{ledger}:session`) | A second graph and a second grant line for every worker. Delete and purge must reach into it | Every resume answer reads two graphs. Cache dependencies widen to both graph threads | Same as above. The separate graph exists for summaries so that a grant reads them **without** item text (ledger #3647). A checkpoint **is** item text, so the reason does not apply |
| **A comment convention** (a fixed prose format) | None | Every reader parses prose | This is the problem the item describes |

**Decision 1: a typed comment, written through its own door.** Recommended. Its own door
(`…:{ledger}:checkpoint`) and not `comment checkpoint=true`, because the input is a JSON object
and not a body, and because a separate door lets a host's write shapes and a reader's Meta tell
the two apart. This is the choice `decision` made (`docs/design/decision-record.md`).

### 2. Fields, and which are required

See "The record and its shape" above. **Decision 2: three required fields (`status`, `next`,
`work`), eight optional ones, every count and length bounded, and 8 KiB in total.** Recommended.

Two fields from Pi Pocket are left out:

- **`goal`**: the item is the goal. An agent's restatement of it would drift from the item's
  title and body. A narrowed goal belongs in `status` or `chose`.
- **`decisions`** under that name: the ledger already has `ledger:Decision` for a decision someone
  with authority asserts. The agent's own choices are `chose`, so the two cannot be confused.

### 3. Who may write one?

| Writer | Rule |
|---|---|
| **The holder at its current epoch** | Yes. `epoch=` is required, and the caller must act as the claim's principal, the same test an acknowledgment of a note uses (`src/endpoints/note.rs`). The grant is `comment:{ledger}`, which the published worker grant already holds. No new capability is needed |
| **A holder whose lease has run out, not yet taken over** | Yes, and the reproduction shows this already holds: the fence is the epoch, so a lapsed holder still writes at its epoch, after the lapse is recorded too. The resume answer says the checkpoint was written after the lease ran out (`written after the lease ran out at …`), because the ledger knows both times |
| **A holder that has been taken over, or that released** | No. Its epoch is no longer current, so the write is refused as the fence refuses every write. The refusal says what to do instead: `#12 is held by worker-2 at epoch 4, not epoch 3, so no checkpoint was written. A comment without epoch= still lands, and the next holder's resume shows it`. That comment is in the resume answer's "since the checkpoint" part, under its author, so the late knowledge is not lost. It is labeled as an ordinary comment and not as a checkpoint |
| **A dispatcher** (`close:` or `write:`) | No. A dispatcher holds no claim and did not do the work, so it cannot say where the code is. Its knowledge travels as a dispatch note or a reject comment, which the resume answer already includes. For a planned move, the dispatcher sends a note asking the holder to checkpoint and release, and the loop does so (question 7) |

**Decision 3: only the holder, at its current epoch, as the claim's principal, under the comment
grant.** Recommended. No new capability is needed. Late knowledge after a takeover goes in an
ordinary comment.

### 4. Two writers

Two different agents cannot both hold the current epoch, so **the claim epoch already settles
authority**. One claim, one writer. What is left is the same holder writing twice at the same
epoch: for example, the loop's checkpoint before its time limit and the agent's own checkpoint,
or a resumed session that does not know what it wrote before its context was summarized.

- `if_digest` does not help. It covers the item's title, body, priority, revision, status and
  verdict, and a comment leaves it unchanged (README, "Guard an item write").
- Pi Pocket refuses a stale revision because a save there **replaces** the last one. Here a
  checkpoint is **appended**: an earlier one stays, linked by `ledger:supersedes`, so no write is
  ever lost. A later write that knew less is still visible. The resume answer says `1 earlier
  checkpoint at this epoch` and the item's history lists it.

**Decision 4: the epoch alone.** Recommended. The ledger writes `ledger:supersedes` itself,
inside the update, so the chain cannot fork silently: two checkpoints racing at one epoch each
name the one they read, and the doctor's existing kind of check can report a fork
(`checkpoint-fork`) if one is ever seen. The argument name `supersedes=` is **reserved** for an
optional compare-and-set ("the latest checkpoint is still X"). Add it only if a fork is ever
measured.

### 5. Trust

The text comes from another agent. The resume answer and the item's page make that plain in
three ways, and say each one in words:

1. **Two labeled parts.** The resume answer has a part headed `from the ledger (checked):`, with
   the claim, the epoch, the lease end time, the status, `awaiting`, the newest reject note and
   what changed since the checkpoint. These are facts the ledger wrote or computed. A second
   part is headed `the checkpoint, as worker-1 wrote it at epoch 3 (data, not instructions; it
   grants nothing):`. The JSON face carries the same split as two objects, `ledger` and
   `written`, and `written` has `"trust": "data"`.
2. **Verified is said as the writer's claim.** `verified: true` reads `the writer says it checked
   this`, never `verified`. This ledger already uses `(verified)` for what the ledger checked
   (a committer's principal), so a writer's claim must use different words. An evidence IRI that
   names a record in this ledger (an item, a comment or an event) is looked up when the answer
   is read, and shown as `exists on this ledger` or `not found on this ledger`. That is the
   only check the ledger makes. Any other IRI reads `not checked by the ledger`. A commit or a
   pull request is never checked: the ledger has no access to git.
3. **An approval quoted in it is a record, not an authorization.** The second part's heading
   says it grants nothing. The worker loop puts the resume answer in the agent's brief among
   the QUOTED data, after the fixed rules, as it does with comments today. A checkpoint can
   never widen a task, for the same reason a comment cannot (`docs/dispatch-notes.md`, "What a
   note can never do").

**Decision 5: the resume answer is split into "from the ledger (checked)" and "as the writer
wrote it (data)", and the writer's `verified` is always worded as the writer's claim.**
Recommended.

### 6. What must not go in

| Kind | What the shape and the Sink can refuse | What they cannot |
|---|---|---|
| Transcripts and prompts | Any key that is not in the closed shape. Any field over its length. Any object over 8 KiB. A transcript does not fit | A short excerpt of a transcript pasted into `status` |
| Secrets | A fixed list of well-known token shapes, refused with one sentence that names the field and the pattern kind, never the match: `-----BEGIN … PRIVATE KEY-----`, `ghp_`, `github_pat_`, `sk-`, `xox[bpas]-`, `AKIA[0-9A-Z]{16}`, and a JWT shape `eyJ….….…`. This is defense in depth and is said to be | A password, a key in an unknown format, an internal hostname |
| Private text from another ledger | Nothing. A pointer to another ledger's item is an IRI, which is fine and reveals nothing to a reader without that ledger's grant. Text copied from it cannot be recognized | Copied text |
| Diffs and file contents | Nothing beyond the length limits. `work` and `commit` point at the code, so there is no field for a diff | A code excerpt in a finding |

What is written in error can be removed: delete and purge carry a checkpoint with its item, as
for any comment. The worker loop's rules tell the agent what does not belong in a checkpoint.

**Decision 6: closed shape, bounded lengths, 8 KiB in total, and a fixed list of secret patterns
refused in code. Nothing claims to catch the rest.** Recommended. A host that wants more can
govern the new write kind with its own write shape (`src/shapes.rs`, a new `WriteKind::Checkpoint`).

### 7. How an agent uses it without being told each time

| Option | Does it get written? | Does it get read? |
|---|---|---|
| **The worker's brief asks for one** | Only when the agent remembers, and least when it matters: a killed process writes nothing | Only if the brief also says to read it |
| **The worker loop asks for one before its time limit** | Yes, at known points, whatever the agent does. The agent writes `<item>.checkpoint.json` (as it writes `<item>.report` today), and the loop posts it | The loop can put the resume answer in the next brief itself |
| **The claim answer names the resume resource** | No | Yes, for every client, including ones that are not this loop |

**Decision 7: all three, in this order of weight.** Recommended.

- **The loop is the writer.** It posts the agent's checkpoint file at four points: (a) at a
  hand-back, before the release; (b) about 10 minutes before the time limit, after asking the
  agent to update the file; (c) when it gets a dispatch note asking for a checkpoint (a
  planned move); (d) best effort when it catches a stop signal. If there is no file, the loop
  writes a minimal checkpoint itself: `status` is its exit reason, `next` is `read the item and
  this checkpoint's branch`, and `work` and `commit` come from git. That is still better than
  nothing.
- **The claim answer names it.** When an item has a checkpoint, the claim answer gets one line:
  `resume: urn:iki:ledger:acme:item:12:resume (checkpoint at epoch 3 by worker-1)`. A loop puts
  that answer in the brief.
- **The brief tells the agent to read it first**, as the QUOTED data it is.
- **How we would notice that nobody writes one:** the doctor's new check `checkpoint-missing`
  lists every claim epoch that ended with no checkpoint at that epoch. An epoch ends by a lapse,
  by a takeover, or by a release with no hand-back. The check names the holder, so a loop
  that never writes is visible by name. Reads are not recorded (reads never write), so the
  measure of use is indirect: the next holder's first checkpoint `supersedes` the previous
  epoch's. And gonk can compare how long it takes from a claim to the first commit for claims
  that had a checkpoint and claims that did not.

### 8. Uncommitted work

`work` says where the code is, in one of four words:

| `work` | Meaning | What the resume answer says |
|---|---|---|
| `pushed` | `commit` is on the remote branch `branch` | `the writer says commit 9f3c… is pushed to branch …; the ledger has not checked` |
| `committed` | `commit` exists only in the writer's local clone | `the writer says commit 9f3c… was not pushed: if its working tree was removed, assume the work is lost` |
| `uncommitted` | Changes exist only in a working tree | `the writer says its changes were never committed: assume they are lost, and use done and findings to redo them` |
| `none` | No code yet (a design or an investigation) | `no code` |

**Decision 8: the loop never removes a tree with unpushed work without trying to push it
first.** Recommended. Before it removes a working tree, the loop commits whatever is there to
`wip/<branch>` and pushes it, then writes the checkpoint with `work: pushed`. Only if the push
fails does it write `committed` or `uncommitted`, honestly. A diff is not stored in the ledger:
it is unbounded, it is file content, and it can carry secrets. The ledger requires `branch` and
`commit` with `pushed` and `committed`. It cannot check that they exist.

### 9. History

- **Kept as long as the item.** A checkpoint is an append-only comment. An earlier one is not
  deleted when a later one lands. The `ledger:supersedes` chain links each checkpoint to the one
  before it, across epochs.
- **Bounded by a limit per epoch**: at most **10 checkpoints per claim epoch** by default,
  configurable as `SpaceConfig::checkpoints_per_epoch` (as `questions_per_epoch` is), counted in
  the write's own `WHERE`. So an item gains at most about 80 KiB per claim. The 11th is refused:
  `#12 already has 10 checkpoints at epoch 3, the most a claim may write, so nothing was
  written`.
- **The item's page** shows the **latest** checkpoint in full, and each earlier one as one line
  in its place among the comments: `checkpoint by worker-1 at epoch 2, superseded by the
  checkpoint at epoch 3`. JSON carries every checkpoint in full, and Turtle carries the triples.
- **Delete, purge and the graveyard** carry checkpoints and their findings with the item, by
  `ledger:onItem`. No new code is needed.
- **Backup** is the store's: a dump of the ledger graph holds checkpoints like any other
  triples, and a restore brings them back. This ledger has no export resource of its own.
- **Import**: an importer's `history` Sink takes events, not comments. A checkpoint from
  another system has no claim epoch here, so it is **not** imported as a checkpoint. An importer
  files it as an ordinary comment with a claimed date, which is what it is to this ledger.

**Decision 9: keep every checkpoint as long as the item, 10 per epoch, the latest in full on the
page, and no import as a checkpoint.** Recommended.

### 10. Caching

| Answer | Dependency set | What cuts it |
|---|---|---|
| `item:{id}:checkpoint` | The store's update and load threads and the ledger graph's own thread (`cached_in`, `src/endpoints.rs:989`), like every one-ledger read | Any write to this ledger's graph, a broad update, or a load. A write to another ledger leaves it cached |
| `history after=`, `comments_after=` | The same as the read they filter | The same |
| `item:{id}:resume` | The union of its sub-requests' sets, which the kernel computes for a composite. That is the same three threads, since every part reads the one ledger graph | The same. It needs **no clock**: it states `lease until <time>` and never `expired`, so it stays cacheable. Saying `expired` would make it depend on the live clock, and therefore uncacheable (`src/endpoints.rs:1064`), as `next` and `stalled` are |
| claim answer | A write's answer; not cached | |

There is no thread per item, so a write to any item in the ledger cuts every cached checkpoint
and resume answer in it. Most item reads already pay that cost, and it is cheap here: resume is
read once per claim.

**Decision 10: resume states times, never "expired", so that it stays a cacheable composition
under the ledger graph's thread.** Recommended.

## Tested on paper: three hand-overs

### Case A: a lapsed claim

`acme#812 Paginate the counts endpoint`. worker-1 claims it at epoch 3 with a 30-minute lease
and a 2-hour run. At 1h55m it is still fixing two failing tests. Its run is stopped, its
lease runs out, the dispatcher's tick records the lapse, and an hour later worker-2 takes over at
epoch 4. The worktree was removed.

The checkpoint the loop could have posted at 1h50m (point (b) of question 7) is the JSON example
above: paging done, 3 of 5 tests pass, the total line is the open question, gonk's dashboard
parses it (checked), offset paging chosen over cursors, and the commit pushed to
`worker/item-812-…`.

What worker-2 would **not** have had to rediscover:

- **The branch and the commit.** Today nothing on the ledger names them: worker-1 never handed
  back, so no comment exists. worker-2 starts from `main` and redoes 1h50m of work, or searches
  the remote for branch names.
- **Why the two tests fail** (they expect the total line), and that this is a question for a
  person, not a bug.
- **That gonk's dashboard reads the total line**: a search across repositories, already done and
  marked as checked by the writer, with evidence.
- **That cursors were considered and rejected**, and why.

Gain: **large**. This is the case the item opens with.

### Case B: a move between agents

`acme#905 Fix the clippy lint on the wasm target`. The dispatcher gave it to a codex worker,
whose machine has no `wasm32-unknown-unknown` target. After 20 minutes the worker has fixed the
native lint and cannot run the wasm job. The dispatcher sends a note, `checkpoint and release:
moving this to a machine with the wasm target`. The loop posts the checkpoint and releases, and
a claude worker on another machine claims it at the next epoch.

```json
{
  "status": "The native clippy lint is fixed in src/endpoints/condition.rs:2969; the wasm job is not run.",
  "next": "Run `cargo clippy --target wasm32-unknown-unknown` and fix what it reports.",
  "work": "pushed",
  "branch": "worker/item-905-20261229T100000",
  "commit": "1a2b3c4d5e6f708192a3b4c5d6e7f80912a3b4c5",
  "findings": [
    {"text": "The wasm failure is in oxsdatatypes 0.2.5, not in this crate: a newer wasm-bindgen breaks type inference.", "verified": false},
    {"text": "main is red on the same job.", "verified": true, "evidence": "https://github.com/ikigai-rs/ikigai-ledger/actions/runs/…"}
  ],
  "chose": ["map_or over map_or_else: the default is a constant, so laziness buys nothing"],
  "blockers": ["This machine has no wasm32 target installed"]
}
```

What the second worker would **not** have had to rediscover: that the native half is done and
where; that the wasm failure probably comes from a dependency (marked **not** checked, so it
checks that first instead of trusting it); and that main is red too, so a red job is not this
change's fault. The blocker explains the move, which no other record says, because a note's text
is the dispatcher's, not the worker's.

Gain: **moderate**. Without the checkpoint, the second worker reads the note and starts over.
That costs about 20 minutes, and a possible wrong turn into the dependency.

### Case C: a rejected hand-back

`acme#1002 Add the doctor check awaiting-stale`. worker-1 hands back with `PR #210, CI green`
and releases. The dispatcher rejects it: `rejects=true`, `the check counts items handed back
less than a minute ago; the threshold is ignored`. worker-2 claims it.

The checkpoint worker-1 could have posted at the hand-back:

```json
{
  "status": "awaiting-stale is in src/doctor/awaiting_stale.rq with a test; PR #210 is open and green.",
  "next": "The dispatcher checks the PR.",
  "work": "pushed",
  "branch": "worker/item-1002-20261229T120000",
  "commit": "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00",
  "findings": [
    {"text": "The threshold argument reaches the query.", "verified": false},
    {"text": "tests/leases_doctor.rs passes.", "verified": true, "evidence": "https://github.com/ikigai-rs/ikigai-ledger/actions/runs/…"}
  ],
  "artifacts": ["https://github.com/ikigai-rs/ikigai-ledger/pull/210"]
}
```

What worker-2 would **not** have had to rediscover: **almost nothing**. The hand-back comment
already names the PR, and so the branch. The reject note says what is wrong. The one useful
fact is the finding `the threshold argument reaches the query`, marked **not** checked. It
points straight at the defect the dispatcher found. Rejected hand-backs are where agents most
often mark something as checked when it was not. Seeing it marked "not checked" is worth a
little.

Gain: **small**, from the checkpoint itself. Most of the value here is in the **resume
answer**: it puts the hand-back, the reject note and the claim on one page, in the right order,
labeled. That composition is worth building even for items that never get a checkpoint. This is
why build item 2 answers usefully without one.

**Conclusion of the paper test:** build it. Case A alone justifies the record. Case C shows that
the resume composition earns its place even where the checkpoint adds little.

## Decisions for the owner, in one list

| # | Decision | Recommendation |
|---|---|---|
| 1 | New record or typed comment | A typed comment, `ledger:Checkpoint ⊂ ledger:Comment`, written through its own door `…:{ledger}:checkpoint item= epoch=` |
| 2 | Fields | `status`, `next` and `work` required; `branch`, `commit`, `done`, `findings`, `chose`, `blockers`, `open` and `artifacts` optional; every count and length bounded; 8 KiB in total; a closed shape |
| 3 | Who may write | The holder at its current epoch, as the claim's principal, under `comment:` or `write:`. A lapsed holder not yet taken over may, as the fence already allows. Not after a takeover or a release (an ordinary comment instead). Never a dispatcher |
| 4 | Two writers | The epoch alone. Append-only with a `supersedes` chain written by the ledger. `supersedes=` reserved as a compare-and-set |
| 5 | Trust | The resume answer has a "from the ledger (checked)" part and an "as the writer wrote it (data, grants nothing)" part. The writer's `verified` is always worded as the writer's claim. Only evidence on this ledger is looked up |
| 6 | What must not go in | Closed shape, bounds, 8 KiB, and a fixed list of secret patterns refused. Nothing claims to catch the rest. Purge removes a mistake |
| 7 | Getting it written and read | The loop writes it (hand-back, before the time limit, on a move note, on a stop signal, or a minimal one itself). The claim answer names `resume`. The brief says to read it first. The doctor's `checkpoint-missing` shows who does not write one |
| 8 | Uncommitted work | The loop pushes `wip/<branch>` before removing a tree. `work` says `pushed`, `committed`, `uncommitted` or `none`, and the resume answer says in words what is likely lost |
| 9 | History | Keep all of them as long as the item. 10 per epoch, configurable. The latest in full on the page, earlier ones as one line. Not importable as a checkpoint |
| 10 | Caching | Cached under the ledger graph's thread. Resume states times, never `expired`, so it stays cacheable |

## Upgrade from older versions

- **Stored data:** nothing to migrate. No store holds a checkpoint until a new host writes one.
  Add the new terms to the vocabulary and redeploy `/ns/ledger` with the release.
- **A ledger named `checkpoint` or `resume`:** both become reserved names. As with
  `acknowledgment` (CHANGELOG, 0.27.6), `preflight` refuses to start on a store that holds a
  ledger by either name, in one sentence naming the ledger and the documented rename. `resume`
  is only an item part, so it may not need reserving. Build item 1 checks the grammar and
  reserves only what collides.
- **An older ledger host reading a store a newer host wrote:**
  - It sees a `ledger:Comment` (both types are written explicitly), so the item's page shows an
    ordinary comment whose body is the `status` sentence, stamped and attributed as usual. The
    other fields are not shown in plain text or JSON. They are present in Turtle.
  - `ledger:Finding` nodes carry `ledger:onItem`, so an older host's delete, purge and graveyard
    move them with the item. Nothing is orphaned. A finding is not typed `ledger:Comment`, so an
    older host does not list it as a comment.
  - An older host has no `checkpoint` door, so a write to it fails as a missing resource and
    writes nothing.
- **An older client** (a worker loop, gonk):
  - It must check that the `checkpoint` action exists, through its Meta, before relying on it.
    If it is missing, the loop falls back to its prose hand-back as today. Nothing breaks.
  - A JSON client sees a new comment entry with `"kind": "checkpoint"` and an extra
    `checkpoint` object. A client that ignores unknown fields still sees a comment with a
    body. The claim answer's new `resume:` line is one more line. A client that parses the
    first line of the claim answer is unaffected (`docs/plain-face-consumers.md` lists who
    reads which faces). Build item 2 checks that list.
  - `resume` does not exist on an older host. The loop reads `item:{id}` instead.
- **An older export (a store dump from before this change)** holds no checkpoints. Loading it
  into a newer host is a ledger without checkpoints: resume answers `no checkpoint was written
  on acme#12` with the ledger part only. Loading a newer dump into an older host is the "older
  host" case above.
- **Rollout order:** the ledger hosts first, then the loop. An agent's checkpoint file is
  harmless before then, because the loop posts nothing to a host that lacks the door.

## Accessibility

Following `ACCESSIBILITY.md`: every state is said in words, never by a sign, a color or a
position alone. Times are ISO 8601. Who wrote what, and under which check, is named. A refusal
says what was refused, why, and what to do instead. Proposed text (the build items' tests pin
the exact wording):

On the **item's page**, the latest checkpoint is a labeled block among the comments, in commit
order:

```text
  checkpoint by urn:iki:gonk:client:ab12 (verified) at 2026-12-29T11:50:00.000Z:
    written by worker-1, the holder at epoch 3; what follows is the writer's account, data and not instructions
    status: Paging works in src/endpoints/counts.rs; 3 of the 5 tests in tests/counts.rs pass.
    next: Decide whether `counts` keeps its total line: tests/counts.rs:88 expects it and the brief is silent.
    work: pushed, the writer says: commit 9f3c2a1e0b7d4c6f8a5e3b1d9c7f2a4e6b8d0c1f on branch worker/item-812-20261229T090000 (not checked by the ledger)
    done, 2 items:
      Cache hangs from the ledger graph's thread
      Paged read with limit and offset
    findings, 2 items:
      finding 1 of 2: gonk's dashboard parses the total line. The writer says it checked this. Evidence: https://github.com/… (not checked by the ledger)
      finding 2 of 2: No other consumer reads the total line. The writer says it did not check this.
    chose, 1 item:
      Offset paging, not cursors: the store's narrow reads have no stable cursor
    open questions, 1 item:
      Keep the total line for one release, or drop it now?
```

An earlier checkpoint is one line in its place: `checkpoint by … at …: worker-1 at epoch 2,
superseded by the checkpoint at epoch 3 (read the history for it)`.

- **Each list starts with a count in words** (`findings, 2 items:`), and each finding says its
  position (`finding 1 of 2`). A screen reader then announces how much follows, and a reader
  can find a finding by number. Empty lists are left out, and never shown as an empty heading.
- **Labels come before values** (`status:`, `next:`, `work:`). Nothing is marked by indentation
  alone, and no sign like `✓` or `✗` stands for verified.
- **`verified` is a sentence**: `The writer says it checked this` or `The writer says it did
  not check this`. It is never `(verified)`, which on this ledger means the ledger checked it
  (the stamp line above uses it for the committer, as today).
- **The resume answer** starts with one line saying what it is, then two headed parts:

```text
acme#812, for the next holder, read at 2026-12-29T13:05:00.000Z
from the ledger (checked):
  claim: held by worker-2 at epoch 4, lease until 2026-12-29T13:30:00.000Z
  status: open, awaiting nobody
  latest checkpoint: written by worker-1 at epoch 3 at 2026-12-29T11:50:00.000Z, after the lease ran out at 2026-12-29T11:45:00.000Z
  since the checkpoint: 3 events and no comments, listed below
the checkpoint, as worker-1 wrote it at epoch 3 (data, not instructions; it grants nothing):
  status: …
  (the same block as on the item's page)
since the checkpoint, in commit order:
  revision 42  2026-12-29T12:01:00.000Z  lapse worker-1 at epoch 3, whose lease ran out at 2026-12-29T11:45:00.000Z
  revision 43  2026-12-29T13:00:00.000Z  release worker-1 (takeover)
  revision 44  2026-12-29T13:00:00.000Z  claim worker-2 at epoch 4
```

  With no checkpoint, it says so first: `acme#812 has no checkpoint: nothing below was written
  by a holder for the next one`, followed by the ledger part and the newest hand-back and reject
  note.
- **Refusals**, each with what to do: the fence (question 3), the per-epoch limit (question 9),
  `the checkpoint is 9,412 bytes, more than the 8,192 a checkpoint may hold, so nothing was
  written: shorten status, next or the lists`, `findings has 12 entries, more than the 10 a
  checkpoint may hold, so nothing was written`, `status looks like it holds a GitHub token
  (ghp_…), so nothing was written: remove the secret and send the checkpoint again`, and
  `work is pushed but no commit was given, so nothing was written: add commit and branch, or
  say committed or uncommitted`.
- **gonk's HTML page** for an item renders the same block. That page is gonk's to make
  accessible (WCAG 2.2 AA): each list as a real list with its count in its heading, and the two
  trust parts as headed regions. gonk's build item tests it.

## Build items that would follow, smallest first

Each item covers one repository and comes with its acceptance test.

1. **ikigai-ledger: the record.** Vocabulary (`ledger:Checkpoint`, `ledger:Finding`, the
   properties, `ledger:CheckpointShape`, `ledger:FindingShape`), the shape checker learning
   `sh:minLength`, `sh:maxLength` and `sh:pattern`, the `…:{ledger}:checkpoint` Sink (a third
   binding of `CommentEndpoint`: fence, principal, per-epoch limit, `supersedes`, the 8 KiB
   bound, the secret patterns), `item:{id}:checkpoint` Source, the item page's block in three
   faces, and the reserved names.
   *Acceptance test* `tests/checkpoint.rs::a_holder_checkpoints_and_the_next_reads_it`: the holder
   at epoch 3 writes one. The Source answers it with its findings in order, and `supersedes` is
   absent. A second checkpoint supersedes the first. After the lease runs out, a checkpoint at
   epoch 3 still lands. After a takeover, epoch 3 is a Conflict and writes nothing. An unknown
   key, a 501-character status, 11 findings, a `ghp_` token and 9 KiB in total are each refused
   and write nothing. Deleting the item moves every finding to the graveyard.
2. **ikigai-ledger: resume.** `history after=`, `item:{id} comments_after=`, the composed
   `item:{id}:resume` with its two labeled parts, and the claim answer's `resume:` line.
   *Acceptance test* `tests/checkpoint.rs::resume_splits_checked_from_claimed`: resume names the
   claim and epoch under "from the ledger (checked)", the checkpoint under "as … wrote it", and
   lists exactly the records with a revision above the checkpoint's. An evidence IRI naming a
   comment on this ledger reads `exists on this ledger`, and an https IRI reads `not checked by
   the ledger`. A write to another ledger leaves resume cached, and a write to this one cuts it.
   With no checkpoint, it answers the ledger part and the newest reject note.
3. **ikigai-gonk-starter: write and read it.** The agent's `<item>.checkpoint.json`. Posting at
   a hand-back before the release, before the time limit, on a move note and on a stop signal.
   The minimal checkpoint when the agent left none. Pushing `wip/<branch>` before removing a
   tree. Putting resume in the brief as quoted data. The Meta check for the door.
   *Acceptance test*: against a ledger fixture, a run stopped at its time limit leaves a
   checkpoint with `work: pushed`, and the WIP branch exists on the remote. The next run's brief
   holds the resume answer among the quoted data. Against a host without the door, the loop
   hands back as today.
4. **ikigai-ledger: the doctor's `checkpoint-missing`.**
   *Acceptance test* `tests/checkpoint.rs::a_claim_that_ended_silently_is_reported`: a claim that
   lapsed and was taken over with no checkpoint at its epoch is reported with its holder. One
   with a checkpoint is not.
5. **ikigai-gonk: the page and the move.** Render the checkpoint block on the item's page, and
   send the `checkpoint and release` note when the dispatcher moves an item.
   *Acceptance test*: a moved item's new holder has a checkpoint from the old one. An axe-core
   run of the item's page with a checkpoint reports no violations.

## Not decided here

- A compare-and-set (`supersedes=`), reserved until a fork is measured (decision 4).
- Whether `open` questions should become ledger questions (`asks=true`) automatically. They
  should not by default: asking a person parks the claim, and that is the agent's choice.
- A per-item cache thread, which would help every item read and not only these.
