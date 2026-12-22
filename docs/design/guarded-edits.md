# Design: a precondition on item edits and closes, checked inside the write

## Decisions (Brian, 2026-12-21)

1. Derive `digest` as tagged SHA-256 over the six length-framed fields in
   `ledger-digest/1`. Emit it as JSON `item.digest` and Turtle `ledger:digest` without storing it.
2. Cover status and close verdict alongside title, body, priority and filed-against revision.
3. Accept optional `if_digest=` on item edit, close, reopen and item Delete only.
   Check it once in the first operation of the update and guard the rest with one marker.
4. Keep plain item output byte for byte unchanged.
5. Refuse undeclared arguments on those four actions. Allow the action's own declared
   inputs plus `content-type`, `received`, `client` and `principal`.
6. Accept `epoch=` on item edit in the same release and check it in the same marker.

The original design spike for ledger #5183 follows. Line numbers are from `main` at `54b795a`
(0.27.9), the commit the report was checked against.

## Recommendation, in one paragraph

Add **`digest`**, a value derived from the item's edited fields: title, body, priority,
filed-against revision, status and close verdict. It is a tagged SHA-256 (`sha256:` and 64
hex digits) over a versioned, length-framed form of those six fields. Nothing about it is
stored. It is an ordinary field in the item's JSON face (`item.digest`) and its Turtle face
(`ledger:digest`). Add an optional **`if_digest=`** argument to the item edit Sink, close,
reopen and the item Delete. Each update checks it once, first, inside the same update. On a
match it writes a short-lived marker that every later operation of the update requires; this is
the close condition's pattern. On a mismatch, nothing is written and the answer is a
**Conflict** that names the expected digest and the one the item holds.

A digest beats the modified time and a counter for three reasons:
- **Comments.** A comment, label, link or claim does not move it.
- **Every item has one.** Items written by older ledgers have one at once, with no migration.
- **No downgrade hole.** A downgrade and re-upgrade cannot leave it stale, because it is
  computed from the fields themselves.

The modified time fails the brief three ways: comments move it, two writes in one millisecond
leave it unchanged, and an importer's past-dated edit does not move it. A counter would be
stale after any write by an older host.

## The claim, checked

The item asserts four things. All four hold on `54b795a`. The reproduction below shows each
one.

1. **An edit replaces title and body with no condition on what the editor read.** The item
   Sink (`src/endpoints.rs:3216-3291`) reads the item (`require_item`, line 3218), builds one
   `replace_one` per field (lines 3232-3244), stamps `modified` (line 3276) and sends the
   batch through `guarded_update` (line 3289). `replace_one_of` (lines 3488-3504) puts only
   "the subject is an item" and an `OPTIONAL` on the old value in its `WHERE`.
   `guarded_update` (lines 1381-1387) adds only the liveness check of ledger #764. Nothing in
   the update depends on the title, body or anything else the editor saw. The Sink's declared
   inputs (lines 3371-3413) are `content`, `priority`, `about`, `revision` and `created`. None
   of them is a precondition.
2. **The close Sink takes no such condition.** Its update is guarded by the claim fence
   (`epoch=`, `fence_clause`, line 6825), by "no status event since the read"
   (`counts::StatusEvents::unchanged`, used at line 5785) and by the close condition's marker
   (`gate.guard`). None of these is about what the caller read.
   - A close of an item that another close has already closed does not refuse. It **edits the
     verdict** (`found_closed` and `reclose_edit`, lines 5776 and 5817).
   - So of two racing closes, one with `done` and one with `wontfix`, both succeed, and the
     later verdict silently replaces the earlier one. The reproduction shows this.
3. **HTTP `If-Match` only narrows the window.** In `ikigai-web` 0.7.0,
   `check_write_precondition` (lib.rs:2360-2412) issues its own `Source` and compares tags. The
   write runs afterward as a separate `issue_body` (lib.rs:2019-2022, then 2037). A second
   writer's check can pass between the first writer's check and its write. Both writes then
   land. The reporter measured 8 ms, and the forced schedule below shows it on every run.
   - A second effect, from reading the code and not reproduced: the precondition's `Source`
     carries no arguments (lib.rs:2375). A read negotiates its face into `as=` (lib.rs:1946).
     So the tag that `If-Match` is compared with is always the default face's tag, whichever
     face the client read.
4. **`if_revisit_by` is the pattern.** It is on the defer Sink (`parse_revisit`, lines
   8293-8331). Its check, `revisit_guard`, is a clause of every operation of the deferral's
   update, and the date write goes last (lines 8137-8181). After the update, the Sink reads
   the stored date back and answers Conflict when it is not the requested one (lines
   8186-8200). Of two racing writers at most one matches, and a mismatch writes nothing, not
   even an edit event.

## The reproduction

The reproduction was a throwaway test file, `tests/zz_guarded_edits_repro.rs`, run on
`54b795a` with the shared fixture (`tests/common`). It was not committed. It has eight tests.
Each one prints what it saw:

- **`a_lost_edit_through_the_doors_if_match`** follows the door's schedule. Ana and Ben each
  read the item. Ana's `If-Match` check runs (a `Source` with no arguments, content-addressed
  as `etag_of` does), then Ben's check runs. Then Ana's Sink runs, then Ben's.
- **`concurrent_edits_both_land`** issues the two edits from two threads, with no door
  involved.
- **The others** read the values this note compares. Each is described where the note uses
  it.

Its output (`cargo test --test zz_guarded_edits_repro -- --nocapture --test-threads=1`, cargo
1.100.1). Lines that print the raw SPARQL result JSON are summarized in brackets. The item IRIs and
the tags differ from run to run, because an item's id carries a nonce:

```text
test a_lost_edit_through_the_doors_if_match ...
ana and ben read: tag 9100ab57ecf7, modified "2026-09-15T00:00:02.000Z"
ana If-Match 9100ab57ecf7: holds
ben If-Match 9100ab57ecf7: holds
ana's Sink: Ok("updated #1 urn:iki:ledger:default:item:01m2h5t2ygcf0nb1esk703d\n")
ben's Sink: Ok("updated #1 urn:iki:ledger:default:item:01m2h5t2ygcf0nb1esk703d\n")
title now: "Ben's title"
ok
test concurrent_edits_both_land ...
concurrent Sink: Ok("Ana")
concurrent Sink: Ok("Ben")
title edit events: [2]
title now: "Ben's title"
ok
test a_second_close_replaces_the_first_verdict ...
ana close done: Ok("closed #1 (done)\n")
ben close wontfix: Ok("closed #1 (wontfix); it was already closed, so only the verdict changed\n")
status "closed" reason "wontfix"
ok
test a_comment_moves_modified_the_tag_and_item_revision ...
before comment: tag eb963bf3ebaf modified "2026-09-15T00:00:02.000Z" itemRevision [none]
after comment:  tag da5e0e61661a modified "2026-09-15T00:01:13.000Z" itemRevision [1]
ok
test which_writes_raise_item_revision ...
filed: itemRevision absent
after edit: itemRevision 1
after label: itemRevision 2
after comment: itemRevision 3
after claim: itemRevision 4
ok
test two_edits_in_one_millisecond_leave_modified_unchanged ...
same-ms edit: modified "2026-09-15T00:00:00.000Z" -> "2026-09-15T00:00:00.000Z", title "Ben's title"
ok
test an_importers_past_dated_edit_changes_the_title_but_not_modified ...
imported edit dated 2020-01-15: title "Source title" -> "Retitled at the source",
  modified "2020-02-01T00:00:00.000Z" -> "2020-02-01T00:00:00.000Z"
ok
test an_undeclared_argument_is_ignored_and_the_edit_lands ...
edit with undeclared if_modified=1999…: Ok("updated #1 urn:iki:ledger:default:item:01m2h5t2ygcf0nb1esk703v\n")
title now: "New"
ok

test result: ok. 8 passed; 0 failed
```

**What the output shows.** The edit can be lost, through the door and without it. Ana gets
`updated #1` and her title is gone. The only record of her edit is an edit event in the item's
history. The close's verdict can be lost the same way.

The heart of the door test, for whoever builds the guard:

```rust
let read = tag(&k, ITEM);                        // both editors read: the same tag
let ana_check = tag(&k, ITEM) == read;           // the door's If-Match, a separate Source
let ben_check = tag(&k, ITEM) == read;           // Ben's check, before Ana's write
let a = try_verb(&k, Verb::Sink, ITEM, &[("content", "Ana's title\n\nAna's body")]);
let b = try_verb(&k, Verb::Sink, ITEM, &[("content", "Ben's title\n\nBen's body")]);
assert!(a.is_ok() && b.is_ok());                 // both land
assert_eq!(json(&k, ITEM)["item"]["title"], "Ben's title");
```

## 1. What value to compare

The brief has three requirements for the value:
- it is an ordinary field in the JSON and Turtle faces;
- it changes when the title, body or another edited field changes;
- it does not change when a comment lands.

The table compares the three candidates the brief names, plus the counter that already exists.

| | `modified` (exists) | `itemRevision` (exists) | A new counter | **A digest of the edited fields** |
|---|---|---|---|---|
| Moves on a comment | **yes** (shown above) | **yes** (shown above) | no | no |
| Moves on every edited field | no: not on a past-dated import edit, not within one millisecond | yes | only if every write path bumps it | **yes, by construction** |
| Write cost | none (stamped already) | none (allocated already) | one more operation in every covered write | **none stored**; the guarded write hashes once |
| Read cost | none | one column | one column | one SHA-256 over the fields per rendered item |
| An item an older ledger wrote | has one | absent until its next event | **absent** | **has one at once** |
| Downgrade, then re-upgrade | consistent | consistent | **stale**: older writes did not bump it | **consistent** |
| False match | same millisecond, clock going back, past-dated import | none | after a downgrade | content changed and then changed back (A to B to A), which overwrites nothing current |

### The modified time

**Writes that move `modified`.** Every write on an item stamps it, through `touch_dated`
(`src/endpoints.rs:1409`) or its own stamp:
- an edit (line 3276);
- a comment, including a hand-back and a keyed comment (line 1795 and lines 1861-1872);
- a close (line 5892) and a reopen (line 6276);
- a claim (lines 6986-7009) and a release (`release_update`, line 6403);
- a deferral or resume (lines 8101-8169) and a revisit write (line 8544);
- a link, on its **from** end only (line 8751, `across.rs:731`; the target is not stamped);
- a label (lines 8935 and 8965) and an `about` change (line 9128);
- a lifecycle move (`flight.rs:333`);
- a lapse (`lapse.rs:353`);
- declaring or removing a condition (`condition.rs:1784` and `1843`).

**Why it fails as the compared value.**
- **Comments move it.** So do labels, claims and lapses. A dispatcher's lease renewal would
  conflict with every guarded edit.
- **It has one-millisecond resolution** (`sparql::iso8601`). It is set to the host's `now`
  with no forward rule unless the date is claimed (`stamp_terms`, line 1464). So two writes
  in one millisecond leave it unchanged (shown above), and a host clock that steps back can
  restore a value an editor already holds.
- **An importer's dated write moves it only forward** (ledger #2928). An edit dated before
  the current `modified` changes the title and leaves `modified` alone (shown above).
- **An import's first value is the source's** (the `modified=` input on append). It can be far
  in the past, and it is equal across items imported together.
- **The read takes the maximum** of several values (`model.rs:3748`).

It costs nothing and every item has it. That is not enough when it neither moves on every
edit nor stays still on a comment.

### `ledger:itemRevision`

`ledger:itemRevision` (`revise`, `src/endpoints.rs:1312`, ledger #4199) is a per-item counter,
allocated by the store. A freshly filed item has none. Every recorded event raises it: edit,
label, comment, claim (shown above), and close, reopen and the rest. It is the commit order of
the item's history, not a content version. It fails the comment requirement, so it is not
the compared value.

### A new counter

A new counter, for example `ledger:edition` raised by the writes that change a covered field,
meets the comment requirement. Its costs:
- **Every covered write path must remember to bump it.** There are many such paths (close,
  reclose, reopen, edit, the importer's replay, and any future path), and the first one that
  forgets reopens the hole silently.
- **Items written before the build have none.** "Absent means 0" is only true until an older
  host edits the item.
- **The downgrade hole.** After a downgrade, an older host edits without bumping the counter.
  After the re-upgrade, a client still holding `N` from before the downgrade matches and
  overwrites the downgrade-era edit. A mixed-version fleet on one store has the same hole all
  the time.
- **The name.** `revision` already means the filed-against revision (`v::REVISION`) and
  `itemRevision` the commit order, so a third counter would need a name that is neither.

### The digest (recommended)

`digest` is derived from the stored fields every time it is read or checked. So it cannot
disagree with them, whoever wrote them and whichever version wrote them.

**The fields it covers.** They are the ones a write *replaces*, where a racing writer can lose
a value:
- title (`dcterms:title`);
- body (`ledger:body`; absent and empty are the same, as `edited_field` already treats them,
  line 3454);
- priority;
- filed-against revision;
- status;
- close reason.

**The fields it leaves out.** These are sets that writers add to and remove from: labels,
`about`, links and comments. A racing add to a set is not lost, so they stay out. Claims, the
deferral and the revisit date have their own guards (`epoch=`, `if_revisit_by=`).

**The form.** The digest is the SHA-256 of `ledger-digest/1`, then each field in the order
above, each as `STRLEN` in decimal, `:`, and the value's lexical form. The status and reason
are their IRIs. An absent value is the empty string. The length prefix makes the framing
unambiguous without a separator that a body might contain. `STRLEN` counts code points in
SPARQL, so the Rust side must count `chars()`, not bytes. The answer is tagged `sha256:`, the
repository's digest convention (Cargo.toml, the `sha2` dependency).

**Read cost.** One hash of a few kilobytes per rendered item, in Rust (`sha2` is already a
dependency). It appears wherever `json::items` renders an item, listings included. That costs
microseconds per row and needs no extra store query, because the listing already loads every
covered field.

**Check cost.** The store evaluates the same hash inside the update. Oxigraph's evaluator
implements `SHA256` (`spareval` 0.2.10, `expression.rs:1128`). The check adds about 600 bytes
to the update and one hash per guarded write.

**Older items, downgrade and re-upgrade.** Every item has a digest the moment the build is
deployed. A downgrade stores nothing that needs cleaning up. After a re-upgrade, a client
holding a digest from before an older host's edit gets a Conflict, which is correct.

**False matches.** Content that goes from A to B and back to A matches A. A guarded write then
lands over A, which is what is current, so nothing current is lost. It is a state comparison,
not a history comparison, and that is what an editor means by "as I read it".

**An item with a defect** (two titles, `model.rs` defects) has no single digest. Its JSON says
`null`, and a guarded write on it is refused with a Conflict that says why. An unguarded write
behaves as today.

**Changing the form.** Covering another field later changes every digest. Outstanding
expectations then conflict once and fail safe. The `/1` in the form is there so that this
happens only on purpose, with a CHANGELOG line.

**The faces.**
- JSON: `item.digest`, a string or `null`.
- Turtle: `<item> ledger:digest "sha256:…"`. It is emitted and never stored, like the faces'
  condition triples.
- Plain: **no new line.** A 71-character hex string read aloud by a screen reader is noise in
  every item's detail, and a person does not type it. A person who edits by hand reads it from
  JSON. This keeps the plain detail unchanged byte for byte, as earlier additions did (ledger
  #4825, #4935). It is a decision for Brian (below).

## 2. It is not the HTTP `ETag`

The door's `ETag` is `etag_of(representation)`, a hash of one face's bytes (`ikigai-web`
lib.rs:2782-2805).

**Why it cannot be the compared value.**
- **It covers the whole view.** That includes comments, `updated:`, labels, the claim and the
  condition lines. A comment moves it (shown above), so `If-Match` would refuse an edit because
  of an unrelated comment.
- **It must differ between faces.** RFC 9110 section 8.8.1 requires a strong validator to
  differ between representations of one resource. The plain, JSON and Turtle faces of one
  item therefore have three tags, and no one of them is *the item's* value.
- **It is checked outside the write** (above).

**How the two relate.** Every face shows every covered field, so a change of `digest` changes
every face's `ETag`. The converse does not hold. The `ETag` stays what it is: a cache
validator and the door's coarse, racy precondition. `if_digest=` is the item-level,
in-the-write guard.

**How a web client uses them.** A web client sends `if_digest` with the write, the way it sends
any argument, and needs no `If-Match`. The door is module-agnostic and cannot translate one into
the other. Its tag should not be derived from the digest either, because the tag has to cover
the whole view.

## 3. The argument

**Name: `if_digest=`**, matching `if_revisit_by=`. Its value is a `sha256:` and 64-hex string,
exactly what `digest` answers.
- A malformed value is `InvalidArgument`, naming the argument.
- An absent argument means unguarded, which is today's behavior.

| Sink | `if_digest=` | Why |
|---|---|---|
| item edit (`urn:iki:ledger:{ledger}:item:{id}` Sink) | **yes** | The lost edit. |
| close | **yes** | The lost verdict. A first close changes status and a reclose changes the reason, and both are covered. |
| reopen | **yes** | Reopen changes status, which is covered. "Reopen only if it is still the close I read" is the reopen twin of the close guard. It is cheap, because reopen already has the status-event loop. |
| item Delete | **yes** | It is the most destructive write. "Delete only if nobody changed it since I read it" costs one clause, and the delete already re-reads before it commits (ledger #2780). |
| defer / resume | no | It covers no field the digest covers, and `if_revisit_by=` already guards its date. |
| claim, release, renew | no | They are guarded by `epoch=` and the claim's own compare-and-set. A claim must not conflict with a text editor, and a claim does not move the digest. |
| comment, label, link, `about` | no | Set additions, which nothing loses. |

**The refusal.** A Conflict, with nothing written: no field, no edit or status event, no
`modified`, no `itemRevision`, no transition-feed entry, no note. Per ACCESSIBILITY.md, it is
one sentence that names the item, both digests and the next step. For example:

> `#12 was not edited: it changed after it was read. This edit expected digest sha256:3f2a… and
> #12 holds sha256:9c41…, last changed at 2026-12-21T20:11:08Z by urn:…:ben. Nothing was
> written. Read #12 again, and send the edit with its new digest if it is still wanted.`

The verb changes with the Sink (`closed`, `reopened`, `deleted`). Both digests are written in
full in the sentence; they are shortened only in this note. The "last changed" clause comes
from the item's latest edit or status event. Naming who wrote last is what lets a person resolve
the conflict. Leave the clause out when there is no such event. The JSON refusal carries
`expected` and `held` as separate fields.

## 4. How it composes, in one update

**Problem: one batch, operations in order.** A guarded write is one store update of many
operations, applied in order under the store's write lock. Each operation sees the effects of
the ones before it. If the digest clause were repeated in every operation, the operation that
replaces the title would change the digest, and every later operation would then fail to
match. That would be a partial write.

**The pattern already exists.** The close condition already solves this
(`condition.rs:2694-2731`, ledger #4825):
1. The **first** operation evaluates the check and inserts a short-lived marker triple only when
   it holds.
2. Every later operation requires the marker.
3. The **last** operation removes it.

No reader ever sees the marker, because it lives only inside one transaction.

**For the digest.** The first operation's `WHERE` holds `live(item)`, the claim fence when
`epoch=` is sent (`fence_clause`), and
`FILTER(SHA256(…) = "3f2a…")` over the bound covered fields. On a close, the check
also includes `events.unchanged()` and the close condition's check. Fold them into the **one**
marker the gate already writes (`gate.guard`). When the gate has no condition, the digest
writes the marker itself.

**After the update, read back the outcome.**
- **The edit.** Today it ignores whether it landed, because `guarded_update` checks only
  liveness. It must instead ask whether its minted edit event exists, as the close does with
  `here` (line 5935).
- **When it did not land**, refuse from a fresh read, in this order, naming every guard that
  fails:
  1. `NotFound` (deleted while in flight);
  2. the epoch's Conflict (`fence_refusal_now`);
  3. the close condition's refusal;
  4. the digest's Conflict.

  A holder whose claim was taken over needs to hear that first. If the content also changed,
  the same sentence says so.

**Close's retry loop.** The close tries up to eight times when a status event lands between its
read and its write (`STATUS_ATTEMPTS`). With `if_digest=` it must not retry. The caller's
expectation does not change between attempts, and a status event changes the digest, so the
retry is certain to fail. Refuse after the first miss. This is the same as `epoch=` short-circuits
today (line 5956).

**Reclose.** A close with `if_digest=` on an item that is already closed is a guarded verdict
edit. Of two racing reclosers at most one lands. That fixes the lost verdict in the
reproduction.

**The edit and `epoch=`.** The item edit Sink takes no `epoch=` today. Adding it costs only the
same `fence_clause` inside the same marker. That is a decision for Brian (below), and is not
needed for `if_digest=`.

## 5. Older hosts

**An older host writes unguarded.** It ignores an argument it does not declare. The
reproduction's `if_modified=` lands an edit on 0.27.9. So does `if_digest=`. There are two ways
a client can tell before it relies on the guard:

1. **The declared inputs.** `Meta` on `urn:iki:ledger:{ledger}:item:{id}` describes the Sink
   action's inputs (`describe`, `src/endpoints.rs:3336`). A client checks for `if_digest` there,
   once per host. Without it, the client does not send the write unguarded: it says so and
   stops, or asks the person.
2. **The face.** An item's JSON without `digest` came from an older host. That is free on the
   read the client does anyway, but it proves only that the *reading* host is new.

**A mixed fleet defeats both checks.** With several hosts on one store behind a balancer, the
read and the write can reach different versions. The upgrade section therefore asks for no
mixed fleet while guarded writes are in use.

**Should the Sink refuse undeclared arguments?** Yes, for the Sinks that take `if_digest=`.
- **What it cannot do:** it cannot protect against an older host, which has already shipped.
- **What it does:** it means the *next* guard argument added to these Sinks cannot be dropped
  silently by a host that has this rule. It also turns typos (`priorty=1` beside a `content`)
  from silent no-ops into refusals.

**The allow-list must not be the declared inputs alone.** The web door adds arguments to every
request:
- `content-type` (`ikigai-web` lib.rs:1962);
- `received`, `client` and `principal` (lib.rs:1976-1985, `is_provenance` at line 4171).

A naive refusal would refuse every web write. The allowed set is the action's own declared
inputs (from its `Description`, so there is one source of truth), plus those transport names.
The idempotency arguments are already declared (`replay::declare`).

**Where the rule belongs.** For every endpoint, it belongs in the kernel (`ikigai-core`), which
already has each action's declared inputs. That is a follow-up for the core, and the ledger can
apply it to its guarded Sinks first.

## 6. The tests the build needs

**The four the item names.** Each is forced with the `Interleave` wrapper of
`tests/close_race.rs`, which holds the live-graph updates until every writer has read, so the
schedule is not left to chance.

1. **Two racing edits, same `if_digest`.** Exactly one answers `updated`. The other is a
   Conflict naming both digests. The graph holds one new title-edit event, the winner's title,
   one `modified` move and one `itemRevision` step.
2. **Two racing closes, same `if_digest`**, both `done`, and again `done` against `wontfix`.
   Exactly one close event. No reclose edit event and no release record from the loser. The
   winner's verdict.
3. **A comment between the read and the edit.** The digest is unchanged and the guarded edit
   lands. In the same test, the `modified` time and the face's `ETag` did move, which records
   why neither is the value.
4. **An edit without `if_digest`.** It behaves as today: last write wins, and the existing
   suites (`dated_replay.rs`, `edit_event_objects.rs`, `close_race.rs`) pass unchanged.

**Also needed:**
- **Parity.** The Rust digest equals the store's `SHA256` over a corpus: an empty body and an
  absent one, astral-plane characters (`STRLEN` against bytes), newlines in the body, absent
  priority and revision, open and closed, every close reason.
- **A mismatch writes nothing.** Asserted over the whole graph: no field, no event, no
  `modified`, no `itemRevision`, no transition, no note. No marker triple remains after any
  write or refusal.
- **Refusals.** A malformed `if_digest` is `InvalidArgument`. An item with two titles answers
  `digest: null`, and a guarded write on it is refused.
- **Composition.**
  - With `epoch=`: each guard failing alone, and both failing, with the order of section 4.
  - With a close condition: met and guarded, unmet and guarded.
  - A reopen and a Delete, each with a stale and with a fresh digest.
  - An importer's dated edit with `if_digest`.
- **Discovery.** `Meta` declares `if_digest` on the four Sinks. An undeclared argument is
  refused on them, and the door's `received`, `client`, `principal` and `content-type` are not.
- **Faces.** The JSON and Turtle faces carry the same digest. The plain detail is byte for byte
  what it was (a `tests/faces.rs` case).

## Upgrade from older versions

The build has to handle these:

- **Nothing is migrated.** The digest is derived, so every item, whatever version wrote it, has
  one on the first read after deploying. No predicate is added to the store, and no shape
  changes. The marker exists only inside one update.
- **An older host ignores `if_digest=` and writes unguarded** (shown above). Release notes must
  say: do not rely on guarded writes until every host that can serve the ledger runs the build.
  Clients check `Meta` for `if_digest` before relying on it (section 5).
- **A mixed-version fleet** is safe for the data. Older writes change fields, and the digest
  sees the change. It is not safe for the guard: a guarded write routed to an older host lands
  unguarded.
- **Downgrade and re-upgrade** need nothing. There is no stored value to go stale or to clean
  up.
- **Refusing undeclared arguments is a behavior change.** A caller that sends a stray argument
  to the item Sink, close, reopen or Delete today, where it was ignored, is refused after the
  build. It goes in the CHANGELOG under Changed, with the allowed transport names listed. Check
  gonk's and the CLI's calls against the declared inputs before release.
- **The JSON item gains one field** (`digest`). It is additive, so `json::SCHEMA` (`json.rs:136`)
  stays 1, as with earlier additive fields. The Turtle face gains one emitted triple in the
  ledger vocabulary (`ledger:digest`, added to `vocabulary.rs` with its comment). Consumers
  that ignore unknown fields and triples are unaffected.
- **A later change to the covered fields** (adding `kind`, say) bumps the form to
  `ledger-digest/2`. Outstanding digests conflict once and fail safe. Note it in the CHANGELOG.

## Original recommendations

1. **The value.** Recommended: the derived `digest` over title, body, priority, revision,
   status and close reason. The alternatives are rejected above: `modified` and `itemRevision`
   move on comments, and a counter goes stale across a downgrade.
2. **Status and close reason in the digest.** Recommended: yes. This makes racing closes
   one-wins under one value. It also means an editor whose item was closed after the read gets
   a Conflict, which is arguably what they want to know.
3. **Sinks.** Recommended: item edit, close, reopen, Delete. Not defer, claim or the set writes.
4. **Plain face.** Recommended: no `digest:` line, for screen-reader noise and byte-for-byte
   stability. The alternative is one labeled line in the detail.
5. **Refusing undeclared arguments.** Recommended: on the guarded Sinks now, with the transport
   names allowed, and propose it to `ikigai-core` for every endpoint.
6. **`epoch=` on the item edit.** Optional. It costs one clause in the same marker. Recommended
   in the same build, because a holder's edit is today the only holder write that is not
   fenced.
