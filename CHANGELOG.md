# Changelog

## Unreleased

### Changed

- A cold `next` with no filter, or a filter admitting more than 500 items, reads the labels of
  the open items only (ledger #5113, `fill_open_labels`): one SELECT joined to `status open`,
  instead of every `label` in the graph kept for the open items in Rust. What `next` answers does
  not change, on any face; `about` and `blocks` are read as before. At 20,000 open items with
  80,000 closed, 1,009 ms, was 1,239 ms; on an operator's queue of 537 open and 12,888 closed,
  27 ms, was 97 ms; with 20,000 closed, 879 ms, was 895 ms; with no closed items, 680 ms, was
  662 ms (Apple silicon, release build, plain face, medians of 9 taken in turns in one build;
  `docs/next-profile.md`). `tests/read_cost.rs` does not change: its closed items carry no
  labels. Tests: `tests/next_label_rows.rs` (the label read's rows do not grow with closed
  items), and `tests/next_open_lead_oracle.rs` with a second seed (closed items with several
  labels, open items also holding `status closed`) asked through every form of the label read.
  Nothing persisted changes.
- The list of ledgers (`urn:iki:ledger:ledgers`) counts each row's `ready` as the open subjects
  less the open subjects held back (ledger #5503, `select::ready_exceptions`), instead of reading
  the IRI of every open item. What the list answers does not change, and every fallback to the
  whole read stays with its refusals (a `blocks` cycle, a ready condition with an open party, an
  open item with two `deferred` values). Ready conditions are read only when the ledger has one.
  After a write, one ledger of 26,000 items (3 in 4 open) lists in 127 ms, was 262 ms; with 1 in
  25 open, 95 ms, was 135 ms; with a ready condition on 1 item in 10, 250 ms, was 352 ms (Apple
  silicon, release build, medians of 9; `docs/next-profile.md`). A ledger with very few items open is
  slower: 10 open of 20,000 list in 38 ms, was 28 ms; the two cross near 1 in 13 open. `tests/read_cost.rs`: the list
  makes more store requests (81, was 66, cold over 8 items per ledger) and reads fewer rows (70,
  was 105). `next` is unchanged. `items` and `open` are computed as before: counting reads would take
  them from 35 ms to about 19 ms at 26,000 items (`measure_inventory_totals_26000`), not yet wired in. Tests:
  `tests/ledgers_ready_oracle.rs` now also runs other seeds and damaged data (an item losing its
  title, number or type, a stray open subject, two `deferred` values, two claims, a link to a
  missing item, an item with both statuses).

### Fixed

- An item past the store's 16 MiB answer can be deleted and purged (ledger #5527). Through
  0.28.6 a delete and a purge read every quad of the item in one `SELECT`, and the store refuses
  an answer over 16 MiB to any caller without `urn:cap:store:answer:*`: an item with 20 comments
  of 900 KB was refused, by a delete and by a purge, under the grants the README publishes (``invalid
  argument `query`: … the answer exceeds 16777216 bytes``), and a secret pasted into it could not
  be destroyed. Now:
  - the one read is tried first, so an ordinary item costs what it did; when the store refuses
    it, the quads' sizes are read per subject (no text), and the quads in ranges of subjects of
    about 3 MiB of text each, in the order of the subjects' IRIs, so the parts joined are the one
    read's rows in its order and the tombstone's hash does not change. A part the store still
    refuses is split; one subject past the bound alone is refused by name. A write between two
    parts makes the commit's count and digest (ledger #5513) differ from the rows read, and the
    delete reads again;
  - a purge counts what the graveyard holds of the item instead of reading it, and removes the
    item's session summaries by name, 2,000 to an update, reading none of their text. The reads of
    text left in a purge: the live item's quads (in parts), for the tombstone's count and hash.
    A recoverable delete still reads the item's session summaries' text in one answer, to archive
    them;
  - no grant is asked for, `urn:cap:store:answer:*` included.

  What remains is in the README under "Some limits of the store's": one subject past 16 MiB,
  more than 100,000 subjects, an item with a blank node, and a recoverable delete's summaries
  past 16 MiB. Timings: an ordinary item sends the store the same requests as before (a
  purge a count where it read the archive, and names where it read the summaries), and costs the
  same within noise. Release build, median of 15 each in a fresh ledger (`MEASURE_COMMENTS=5,1000
  cargo test --release --test delete_past_limit -- --ignored --nocapture measure`, which now
  times a purge too), 0.28.6 and this change run in turns on a shared Linux host: 5 comments,
  delete 15.9, 12.5 and 12.5 ms before, 12.5, 12.8 and 14.9 ms now; purge 11.7, 12.4 and
  19.4 ms before, 11.6, 11.5 and 12.0 ms now. 1,000 comments, delete 424 ms before (min 182,
  a noisy run; 195 ms in a run of its own), 196 ms now; purge 101 ms before, 92 ms now. For an item
  of 20 comments of 900 KB, refused before, the slowest store request in a debug build is the one
  read the store refuses (about 1 s), a fifth of the store's 5 s default budget; under a load
  average near 12 the test once ran past that budget. Tests: `tests/delete_past_answer.rs` (a
  delete then a purge, and a purge of a live item, each of 20 comments of 900 KB under the
  published grants, both failed on 0.28.6; a comment written between two parts is archived; one
  subject past the bound is refused by name, the item whole). `tests/delete_past_limit.rs`'s stop in a purge's summaries is
  now before their one removal.
- A delete that retries no longer takes another delete's archive with it (ledger #5527). A
  recoverable delete whose commit lost to a write took out of the graveyard what its last
  attempt archived and its new read no longer held, a write decided by that read; if the item
  was edited back to those quads and another delete archived them, committed and answered
  "recoverable" in between, they were lost from both graphs (the item's old title, in the forced
  order of `tests/guarded_delete_archive.rs`, which failed on 0.28.6). Now a retry takes nothing
  back, as a guarded delete that misses does since ledger #5526: the graveyard may hold quads the
  item had before the racing write, beside what the tombstone counts, and a purge of the item
  clears them. `tests/data_safety.rs` now expects the graveyard to hold at least what the
  tombstone counts, not exactly it. Also tested: a purge of a live item after a guarded delete
  missed leaves no quad of it in any graph.
- A guarded delete that misses no longer takes another delete's archive with it (ledger #5526).
  Through 0.28.6 a delete with `if_digest` whose commit lost to an edit, and whose guard then no
  longer held, removed the quads it had archived, in a write after the read that decided it; an
  unguarded delete that archived and committed in between answered "23 quad(s) moved to … and
  recoverable" and 12 of them, a comment among them, were in neither graph. Now a guarded delete
  that misses leaves its archive, as a delete refused after too many tries already did; no reader
  shows the graveyard while the item is live. Quads edited away after that archive may stay in
  the graveyard beside the item; a purge of the item leaves none. The take-back when a purge
  marked the item meanwhile stays: it removes only what that purge was asked to destroy. What is
  read and answered does not change, and no store request or row changes on any read. Tests:
  `tests/guarded_delete_archive.rs` (the forced order, fails on 0.28.6; what stays behind and the
  purge that clears it), and `tests/close_race/guarded.rs`, which now expects the missed
  delete's archive.
- An item whose text and comments pass 1 MiB can be deleted (ledger #5513). Through 0.28.6 a
  recoverable delete spelled every quad it moved into one `INSERT DATA` for the graveyard and
  named each one twice more in its commit, so the store refused the delete past its 1 MiB bound
  on a SPARQL text (`MAX_SPARQL_BYTES`), naming `content`, an argument the caller never sent:
  five comments of 900 KB were refused at 4,505,868 bytes, and an item with 1,000 ordinary
  comments at 1,971,849. Nothing was lost; the item stayed. Now:
  - the archive is written in batches, each under the bound, the graveyard first and the live
    graph last as before, so a stop after any batch leaves the item whole and readable, and a
    second delete finishes the job. Every batch that holds a quad of a comment, an event or a
    session summary also holds the edge that names its item, and a removal in batches takes those
    edges last, so a purge after a stop finds everything the stopped delete wrote;
  - the commit spells no quad. Its `WHERE` has the store compute the count of what the item's
    selector matches and a SHA-256 over each quad's hash (subject, predicate, object with its
    kind, datatype and language tag), sorted, and its `DELETE` removes what the selector matches
    only while both equal those of the quads read and archived. A write that raced the delete
    makes it match nothing, and the delete reads, archives and commits again, as since ledger
    #2780. SPARQL does not promise the order `GROUP_CONCAT` sees; a store that summed in another
    order would make the digests differ, and the delete would refuse with the item whole, never
    remove too much. "No dependent it did not read" is checked the same way, by a count and a
    digest of the dependents' IRIs, and the list of dependents is written under a `PREFIX` per
    namespace, so the commit is a few hundred bytes plus 70 to 76 bytes a dependent: 10,000
    dependents fit and 14,000 were refused, whatever their text;
  - every other place that spelled stored text into one update is batched too: the retry's
    removal of the stale part of an earlier archive, the take-back after a guarded miss, the
    take-back when a purge marked the item, and both halves of moving the item's session
    summaries. Summaries leave the session graph only after all of them are in the graveyard,
    and the check for a purge's mark still comes after the last batch.

  What still bounds a delete and a purge is reading the item: the store refuses an answer over
  16 MiB to any caller but root, so an item whose text and comments pass that (20 comments of
  900 KB) is refused, whole, as before.

  One path for every size. A recoverable delete, release build, median of 15 each in a fresh
  ledger (`cargo test --release --test delete_past_limit -- --ignored --nocapture measure`): 5
  comments 20.7 ms and 17.7 ms in two runs on 0.28.6, 21.6 ms now; 100 comments 63.8 ms before,
  38.5 ms now; 1,000 comments refused before, 185 ms now. Tests: `tests/delete_past_limit.rs`.

## 0.28.6

### Added

- A page of one item's comments (ledger #5496): `comment` answers Source with `item`, `limit`
  (1 to 250, default 50), `before` (a comment's IRI) and `max-bytes` (1 to 16777216, default 1048576, each
  comment counted as the face writes it, so it bounds the JSON answer), newest first, in
  exactly the reverse of the item's own order. JSON (`schema` 1) carries `ledger`,
  `item`, `total`, `comments` (as the item's JSON writes them) and `next`; plain and Turtle
  faces too. The page is chosen by the comments' keys before any text or checkpoint is read,
  so an item with megabytes of comments answers a page in the time its keys take. A comment
  with two values of an order key (written around the Sink) is listed once, on the page and
  in the item's own document. It needs the grant that reads
  the item. `item:{id}` takes `comments=all|last|none` with the meaning, default and refusals it
  has on `items`; without it the answer is unchanged. `decision` gains no Source. An older
  ledger refuses Source on `comment` as unsupported. A page reads the lengths of its chosen
  comments' text first and loads only as many as can fill it, so twenty comments of 900 KB
  page under the store's 16 MiB answer bound. An item pages up to about 54,000 comments, the
  keys the store answers in 16 MiB; past that, and for one comment larger than the store's
  bound, the refusal names the item or the comment, never `query`. Every refusal ends with
  "Nothing was read" in its own sentence. Tests: `tests/comment_page.rs`.
- ⚠ The public `model::Comment` has a new public field, `checkpoint: Option<Checkpoint>`
  (ledger #5456): code outside this crate that builds a `Comment` by struct literal must now
  give it (`checkpoint: None` for a plain comment).
- `claim_digest` on every item's JSON face and `ledger:claimDigest` on its Turtle face, and
  `if_claim_digest=` on close (ledger #5487). A close can now say "only if nobody has claimed
  it since I looked": the close's update checks the claim digest in its first operation, so a
  claim or hand-back that lands between the read and the write, or the release of a claim the
  closer saw, leaves nothing written, and the refusal says who holds the item now. The claim
  digest covers holder, principal, claim epoch and awaiting, not the lease's end, under
  `ledger-claim-digest/1`; the epoch counts only while somebody holds the item, so an
  unclaimed item has one claim digest whatever its past, and a close with it is accepted
  after a claim and release in between.
  `digest` does not change. Tests: `tests/close_race/claim_digest.rs`.
- The doctor's `priority-duplicate` check lists an item holding more than one priority, with
  the remedy: set the priority again, which keeps one value. Nothing is rewritten.
- A checkpoint on an item, written by its holder (ledger #5456, build item 1 of
  `docs/design/checkpoints.md`). `urn:iki:ledger:{ledger}:checkpoint item= epoch=` takes one
  JSON object of at most 8 KiB (`by`, `status`, `next` and `work` required; `branch`, `commit`,
  `done`, `findings`, `chose`, `blockers`, `open` and `artifacts` optional, each bounded) and
  writes a comment typed `ledger:Comment` and `ledger:Checkpoint`, in one update with its
  findings (`ledger:CheckpointFinding`, each with `ledger:onItem`), the claim's holder and lease
  end, and `ledger:supersedes` naming the item's previous checkpoint. Only the holder at its
  current epoch, as the claim's principal, under `comment:` or `write:`; at most 10 per epoch
  (`SpaceConfig::checkpoints_per_epoch`), counted in the update. A checkpoint never hands back,
  rejects or asks, and never changes `awaiting`, whoever writes it. The object is checked
  against the closed shapes `ledger:CheckpointShape` and `ledger:CheckpointFindingShape`, and a
  value that looks like a well-known secret (`ghp_`, `github_pat_`, `sk-`, `xox?-`, `AKIA`, a
  private key, a JWT) is refused. `urn:iki:ledger:{ledger}:item:{id}:checkpoint` reads the
  latest one in plain, JSON and Turtle, hung from the ledger graph's own thread. The item's
  page shows the latest checkpoint as a labeled block and each earlier one as one line; JSON
  comments gain `"kind": "checkpoint"` and a `checkpoint` object with `"trust": "data"`.
  Only the arguments Meta declares are taken; any other is refused. A `key` already in use
  answers the existing checkpoint only when it is the same checkpoint on the same item, and is
  a Conflict that writes nothing otherwise. On the plain faces, control characters and
  invisible or reordering characters (U+2028, U+2029, the bidirectional controls, U+200B,
  U+200E, U+200F, U+FEFF) in a writer's value are shown as escapes.
  Tests: `tests/checkpoint.rs`, `tests/checkpoint_in_update.rs`.
- The in-crate shape checker reads `sh:minLength`, `sh:maxLength` and `sh:pattern`.

### Fixed

- An item holding more than one value of a single-valued field reads the same whatever order
  the store returns its rows in (ledger #5112). Until now the first row decided, so the rule
  depended on the store. The rule now, applied in Rust after the rows are read: for priority,
  the most urgent value (the lowest number); for status, open when any value is open; for
  every other single-valued field, the value that sorts first. An item with one value of
  each, which every current writer leaves, reads exactly as before.
- `next`'s readiness read starts from the open items rather than testing every item. A cold
  `next` with no filter takes 13% less at 20,000 open items with four closed for each, and
  26% less on a queue of 537 open and 12,888 closed; the list of ledgers 11% and 20% less
  (`docs/next-profile.md`). Every answer is the same: `tests/next_open_lead_oracle.rs`
  compares each face, filter and `limit=` with the read it replaced.
- The list of ledgers (`urn:iki:ledger:ledgers`) counts each row's `ready` from small reads
  (ledger #5467). Since 0.27.8 each row ran the whole readiness read behind `next`, which loads
  thirteen fields of every open item, sorted, and the list is one cached answer that a write to
  any ledger it shows drops. The count now comes from the open items' IRIs, the items that are
  claimed, awaiting or deferred, the `blocks` edges, the blockers in other ledgers, the ready
  conditions and the standing offers, subtracted in Rust. A `blocks` cycle, a ready condition
  with an open party, or an item with more than one `deferred` value still takes the whole read,
  with its refusals word for word. Each small read is a kernel sub-request that names no
  instant, so a ledger nobody wrote to answers them from the kernel's cache; the list asks the
  standing offers in a form that names no instant and compares a place's end in Rust (`next`
  keeps its query). One ledger of
  26,000 items, a claim, then a read of the list: 573 ms before, 260 ms after (medians of 9, same
  machine). The list answers the same fields and numbers on every face, for every caller, and an
  offer that runs out still changes `ready` at its end. Tests: `tests/ledgers_ready_oracle.rs`
  (the count and its instant against the whole read after random writes),
  `tests/ledgers_row_cache.rs`. Measurements: `docs/next-profile.md`, "The list of ledgers".

### Upgrade from older versions

- Nothing stored changes in this release; no migration runs. An older client ignores `claim_digest`. An older
  ledger refuses `if_claim_digest` by name, so a client must look for the argument in the close
  action's contract (its Meta) before sending one. Redeploy the vocabulary at `/ns/ledger` for
  the new term `ledger:claimDigest`.
- `checkpoint` is a reserved ledger name. `ikigai_ledger::condition::preflight` refuses to
  start over a store holding a ledger named `checkpoint`, in one sentence, as for
  `acknowledgment`; rename it on the old release first.
- New vocabulary terms: deploy `/ns/ledger` by hand with this release.
- An older host reading a store a newer host wrote shows a checkpoint as an ordinary comment
  whose body is its status; its other fields show on no face, and its findings move with the
  item on delete and purge (they carry `ledger:onItem`).
- `model::Comment` gains the public field `checkpoint`.

## 0.28.5

### Fixed

- A write to one ledger no longer shows in another ledger's answers (ledger #1552). The doctor,
  and the JSON of the stalled list and of an item's waiting line, say when they were checked.
  All three were computed again after a write to any ledger, so anyone who could read one
  ledger's doctor could see its time move when another ledger was written: that something was
  written, not what or where. Each now hangs from its own ledger's graph, as the listings do,
  and stays cached through writes elsewhere. Tests: `tests/listing_cache.rs`.

### Upgrade from older versions

- Nothing stored changes; no migration is needed. Redeploy the vocabulary at `/ns/ledger` for
  its version change.

## 0.28.4

### Fixed

- Item and ledger session listings order timestamps by instant, including when the store
  removes trailing fractional zeros (ledger #5366). JSON retains the stored lexical form,
  so readers must not expect a fixed number of fractional digits.
- One ledger's ids no longer show how much other ledgers on the same host write (ledger
  #5399). `mint_id` numbered every item, comment and event from one counter for the whole
  process, so the gap between two ids of your own ledger was the number of ids every ledger
  minted in between: 1 with no write by another tenant, 8 after seven of its comments. Each
  ledger now has its own counter and its own random nonce, drawn on its first mint in the
  process. Ids keep their shape (23 characters of Crockford base32), still begin with the
  millisecond of minting, and still sort in mint order within a ledger, so comments written
  in one millisecond list in the order they were written. Two ledgers of one process are
  kept apart by their nonces, as two processes always were. What an id reveals is now said
  in the README's "Identity" section. Tests: `tests/id_isolation.rs` and three new unit tests
  beside `mint_id`.

### Upgrade from older versions

- Nothing stored changes; no migration is needed. Redeploy the vocabulary at `/ns/ledger`
  for its version change.
- Nothing stored changes and nothing parses an id, so ids minted before this change stay
  valid and need no migration; a host moves to this version and back freely. Ids minted
  before it already show the old process-wide gaps, and still do.

## 0.28.3

### Added

- One claim period to resume after an answer, before an item counts as stalled (ledger #5301,
  decided by Brian on 2026-12-27). Once the answer to the last waiting question clears the
  wait, the holder has the claim's own lease length (`ledger:lease`), counted from the answer's
  time, to resume: until then `next` excludes the item as `claimed` with its holder, the
  `stalled` view and the doctor's `lease-expired` leave it out, and the `lapse` sweep records no
  lapse and adds no label. The claim runs out at the later of that and `ledger:leaseExpires`.
  Only an answer to a question asked at the claim's current epoch counts, the latest if several;
  an ordinary comment, a withdrawn question, a wait that ended with no answer and a takeover's
  new claim give none, and a claim with no lease never runs out, as before. One rule,
  `model::answer_grace`, read by all four. A cached `next`, `stalled` or doctor answer expires
  when the grace ends. Nothing stored changes: no lease is written or extended, the item's JSON
  shows the lease's own end, and renew, takeover, release and claim accept and refuse as
  before. `ReadySet` gains a public field, `grace`. The doctor's stored queries take two more
  placeholders, `$IN_GRACE` and `$GRACE_ENDS`. **An older host** shows the item as
  `lease-expired` and `stalled` during the grace, and a lapse its sweep records stays recorded.
  Replaces the test `an_answered_item_with_a_past_lease_is_stalled_as_any_claim_is` with
  `tests/question.rs::grace::an_answered_item_has_one_claim_period_to_resume`.

### Upgrade

- Nothing stored changes, so a host moves to this version and back with no migration. Redeploy
  the vocabulary at `/ns/ledger`: only its version changes.
- **Upgrade every host that serves the ledger before any worker asks**, as for 0.28.2. A host
  without this version calls an answered item stalled as soon as its lease has run out.

## 0.28.2

### Added

- What waits for a person is listed, and no longer called stalled (ledger #5263, step 3 of
  `docs/design/question.md`). `items awaiting=person|dispatcher` lists the items waiting on a
  question or a hand-back; any other value is refused in one sentence naming the two it takes.
  `next` excludes an item whose holder asked a question as `why: "awaiting-person"` with
  `holder` and the reason "waiting on a person to answer a question from <holder>" (it was
  `awaiting-dispatcher`); a handed-back item reads as before. Every item JSON gains
  `awaiting_at` (the stored `ledger:awaitingAt`; absent when the item waits for nobody) and
  `blocking` (how many open items of this ledger it blocks, a claimed one included; absent
  when 0). The doctor's `lease-expired` skips an item awaiting a person, and the new check
  `question-stale` reports a question waiting longer than `question-age` (default 24h), by the
  question's age. A question whose wait ended with no answer and nothing on the ledger to say
  why (the shape a 0.28.1 host leaves when a dispatcher's comment cleared it) has the state
  `ended` and the line "no longer waiting: the wait ended with no answer, and nothing on the
  ledger says what ended it"; answering it is refused. `QuestionState::Ended` and
  `Excluded::AwaitingPerson` are new variants. **Upgrade every host that serves the ledger
  before any worker asks**: a host at 0.28.1 or older shows a question as a raw IRI, reports
  its item in `next` as handed back, and clears the question on any dispatcher comment.
  Unchanged on purpose: once the answer clears the wait, the item is any claimed item, so a
  lease long past shows it in `stalled` and `lease-expired` until its holder renews.

- An agent can ask a person a question and keep its claim (ledger #5261, step 1 of
  `docs/design/question.md`). `comment asks=true epoch=<n>` writes the question comment
  (`ledger:question`, `ledger:questionEpoch`, `ledger:questionHolder`) and sets
  `ledger:awaiting <urn:iki:ledger:awaiting:person>` in one update. The claim, its epoch and
  its lease do not change. Only the holder at the current epoch may ask, never on a closed or
  handed-back item, and at most 2 times per claim epoch, counted in the update's own `WHERE`
  (`SpaceConfig::questions_per_epoch` changes the number; 0 turns asking off). JSON
  `item.awaiting` gains `"person"`; a comment gains `"kind": "question"` with `epoch`, `holder`
  and `state` (`waiting`, `answered`, `withdrawn`). A comment's write answer gains `question`
  when the comment left a question waiting. `ledger:questionChoice` is reserved and not written.
- The JSON of an item says when it closed (ledger #5285): `closed_at`, the stored
  `ledger:closedAt` in the format of `created`, or `null` while open or when no date is stored
  (never another date in its place), and `closed_at_source: "import"` only for an imported
  date. On `item:{id}` and on every `items` and `next` row, read in the list's existing query
  (no measurable cost at 5,000 items). A reopened item shows `null`; closed again, the latest
  close. The plain face of a closed item gains a `closed:` line after `updated:`. The public
  struct `model::Item` gains `closed_at` and `closed_at_claimed`, and `json::Item`
  `closed_at` and `closed_at_source`: code that builds `model::Item` literally adds them.
- The public struct `model::Comment` gains the field `question` (`Option<model::Question>`), and
  `json::Answer` the field `question`: code that builds either literally adds them.

- A person answers a question (ledger #5262, step 2 of `docs/design/question.md`):
  `note item= epoch= answers=<question>`, under `close:` or `write:` with a principal, writes the
  note to the holder at its epoch with `ledger:answers <question>` and, once no other question
  on the item waits, clears `ledger:awaiting` in the same update. Two questions share the one
  wait: answering one leaves the item awaiting a person, and the answer to the last one waiting
  clears it; a withdrawn question counts as settled. The first answer wins, checked in the
  update's own `WHERE`: a second is a `Conflict` naming who answered and when, and writes
  nothing. An answer to a withdrawn question is a `Conflict`; to a comment that is not a
  question, or to another item's question, `InvalidArgument`.
- The transition feed gains the kinds `asked` (written in the question's update) and `answered`
  (in the answer's). A question asked on a host at step 1 has no `asked` entry; answering it
  writes only `answered`, and nothing is back-filled.
- Faces that show who answered and under which grant: the question's line `question from
  worker-1 at epoch 1, answered by <principal> at <time> under the dispatcher grant`, the note's
  line `answers question: <iri>`, and in JSON the question's `answer` (`note`, `by`, `at`,
  `grant`) and the note's `answers`. Turtle carries `ledger:answers`. Vocabulary: `ledger:answers`.
- The public struct `model::Comment` gains the fields `question` (`Option<model::Question>`) and
  `answers` (`Option<String>`), `model::Question` the field `answer` (`Option<model::Answer>`),
  `json::Comment` the fields `answer` and `answers`, and `json::Answer` the field `question`:
  code that builds any of them literally adds them.

### Changed

- A dispatcher's ordinary comment, and `rejects=true`, still clear a hand-back but leave a
  question waiting; the answer says the question is still waiting, that a comment does not
  answer it, and that a release, close or hand-back ends it. A hand-back, release, takeover,
  close or reopen ends a waiting question, and a question a hand-back ended stays withdrawn when
  a later question at the same epoch waits.
- `note answers=` names the question a note answers. Before 0.28.2 the argument was dropped and
  the note written as an ordinary note.
- The sentence a comment answers when it leaves a question waiting now says how to answer it:
  `the question is still waiting: a comment does not answer it, a note with answers=<question>
  does, and a release, close or hand-back ends it`.
- A wait on a person with no question really waiting (what a 0.28.1 release or takeover leaves)
  is cleared by a first claim, in the claim's own update, and by a dispatcher's comment.

### Not yet: no worker should ask

- `next` reports an item awaiting a person as handed back, awaiting the dispatcher
  (`why: "awaiting-dispatcher"`), on this version too, not only on older hosts.
- Once the lease runs out, the doctor's `lease-expired` advises a takeover or a release, and
  either ends the question.

### Upgrade

- **Upgrade every host that serves the ledger before any worker asks.** A host at 0.28.1 or
  older that reads a question shows the raw IRI, reports the item in `next` as handed back,
  clears the question on any dispatcher comment, and leaves `awaiting person` behind when it
  releases or takes over the claim. Redeploy the vocabulary at `/ns/ledger`: it gains
  `ledger:answers` and the `asked` and `answered` transition kinds.
- A host at 0.28.1 or older takes `note answers=` and drops the argument: it writes an ordinary
  note and leaves the question waiting. Upgrade every host before anyone answers, too.
- A feed follower that knows only the older kinds sees `asked` and `answered` entries; one that
  matches kinds exactly should skip a kind it does not know.

## 0.28.1

### Fixed

- Version 0.28.0 refused item deletes from the command line because it sends an empty
  `content` argument (ledger #5212). Version 0.28.1 accepts these deletes again.
  Nonempty content and other undeclared arguments are still refused. Stored data is
  unchanged and no migration is needed.

## 0.28.0

### Added

- Item edit, close, reopen and item Delete accept `if_digest=` (ledger #5187). Read the
  digest from JSON `item.digest` (schema 1) or Turtle `ledger:digest`. It covers title,
  body, priority, filed-against revision, status and close verdict. A mismatch returns
  Conflict and leaves the item unchanged. Item edit also accepts `epoch=`. Plain item
  output is unchanged. Redeploy the 0.28.0 vocabulary at `/ns/ledger`.
- Item edit, item Delete and reopen now accept `as=application/json` and return a JSON
  `Answer`. The outcome is `updated` for an edit, `deleted` for a deletion, and
  `reopened` or `unchanged` for a reopen.
- **Upgrade every host serving the ledger before relying on guarded writes.** An older
  host ignores `if_digest=` and writes unguarded. Clients must check the action's
  `Meta` for `if_digest` first. A new reading host cannot vouch for a different writer.
  Digests are computed on read, including for older items. No migration is needed.

### Changed

- Item edit, close, reopen and item Delete now refuse undeclared arguments with
  InvalidArgument. Each accepts its own declared inputs and the transport arguments
  `content-type`, `received`, `client` and `principal`. Check scripts for stray
  arguments before upgrading.

## 0.27.9

- A close or ready condition reads a party in another ledger through its mirror (ledger #5136, step 3 of `docs/design/close-condition.md`). **Disclosure: a reader of this ledger sees a linked party's close reason and evidence IRIs.** Admitting the cross-ledger link admits them, as it already admitted whether the party is open; nothing else of the other item (title, body, comments, labels) is mirrored. The mirror gains `ledger:mirrorFormat 2`, `ledger:subjectClosedReason` and `ledger:subjectEvidence` (the standing close's evidence), written by the same compare-and-set mirror write; `ledger:mirrorVersion` keeps its meaning (the subject's event count) and its race guarantee. The missing query counts such a party done when the mirrored close is `done` with evidence of each required kind; otherwise it is `open`, `closed, not done` or `evidence missing`, as a party here. The condition's faces show the mirrored reason and evidence IRIs (`by` in JSON). A `related` edge into another ledger has no mirror and still counts as missing.
- A close that finds the item already closed (a verdict edit or an evidence join) now records an edit event of the new `ledger:editKind` `close`, carrying `ledger:closedReason` and the evidence IRIs it sent, so the mirror's `mirrorVersion` moves and the later of two racing re-closes always wins its mirror write, with the compare-and-set unchanged. The history shows it as `close wontfix, evidence …` (JSON kind `close`, with `reason` and `evidence`). Redeploy `/ns/ledger` when releasing.
- **Upgrade:** no migration. A mirror written by 0.17.0 to 0.27.8 (no `mirrorFormat`) is read as it is: its party is missing with the new `why` `mirror from an older release` (class needs a person, JSON status `older-mirror`), in words that name the older mirror and the refresh: link it again from the other ledger, or let the subject's next close, reopen or link rewrite the mirror, in one update. An older release reading a format-2 mirror ignores the added facts and still counts the party missing. Vocabulary 0.27.9, new terms only: redeploy `/ns/ledger` when releasing.

- A `next` that narrows (`kind`, `labels`, `without`, `about`, `parent` or a search) no longer reads every open item (ledger #5111). The filter runs in the store first; `next` then reads the admitted items, the open items that block them, and only whether each item upstream (blocking, directly or not) or downstream (blocked, directly or not) of an admitted one is open, plus, for a ready condition that waits on an open item, what the admitted items wait for. Its answers are unchanged, byte for byte (`tests/next_narrowed_oracle.rs`). **One intended behavior change:** a `blocks` cycle, or a cycle through a ready condition, that no admitted item is upstream or downstream of (or waits for) no longer makes a narrowed `next` refuse; a cycle elsewhere in the same connected graph does not count either. An unnarrowed `next` still refuses for any cycle. A filter that admits more than 500 open items takes the whole-ledger read, as 0.27.8 did, because listing many items by name costs more than one scan; the answer is the same bytes on either read and the cycle rule above holds on both. Measured against 0.27.8 built from the merge base (`docs/next-profile.md`, "Narrowed `next`"): every filter at or under 500 admitted items was faster, from 2.9x (500 items, plain face, 5,000 open) to 132x (the operator's `kind=` the rare kind, JSON face); every filter above 500 admitted items took 0.97 to 1.02 times 0.27.8's time, inside the noise of up to 5.5% measured between two passes run in opposite orders. Nothing persisted changes.

## 0.27.8

- **Upgrade every host serving `next` or accepting claims for a ledger before declaring a ready condition.** Older releases ignore `ledger:readyWhen` and can offer or claim a held item. The declaring write names this risk. A 0.27.6 store needs no migration and items without a ready condition keep their existing readiness rules.
- Ready conditions (ledger #4826, step 2 of the close-condition design) share the condition resource, declaration syntax, evidence kinds and acknowledgment Sink. Use `when=ready` to declare or remove one. Ready conditions do not take `ledger:overridable`; close conditions are independent and unchanged.
- `next` checks all open ready conditions in one graph-scoped missing query. It excludes unmet items with a reason in words and the first missing row in JSON. The inventory reports the same unfiltered ready count, and item details show what they are waiting for. A ready condition can form a cycle with another ready condition or a blocks link; `next` refuses with the cycle named. A first claim also checks readiness and refuses an unmet condition; `early=true` under the claim grant bypasses only that check. Only a claim that bypasses an unmet condition records `ledger:claimedEarly true` on the claim event. Renewals continue even when readiness changes. `items without=blocked` is unchanged. Cross-ledger parties are missing until their close evidence is mirrored in a later release.
- The vocabulary activates `ledger:readyWhen` and documents `ledger:readyCount` on ledger summaries. The new `ledger:claimedEarly` predicate records an explicit early claim; no grants are added. Older claim records have no such predicate and read as no override. Redeploy `/ns/ledger` when releasing.
- `next` accepts `excluded=all|count|none` on each face. `all` remains the default. Compact modes avoid loading full excluded items. Nothing persisted changes (ledger #5039).
- A cold `next` no longer probes every open item for a standing offer (ledger #5009). The query that finds offered items, and items with live waiters, joined every open item to the offers and places it found. It took 0.45 s at 50,000 open items even when nothing was offered. It now checks "open" as a filter over the few rows it finds, and takes under a millisecond. The answer is the same, and nothing stored changes. `docs/next-profile.md` has the measurements of `next` by queue size: what grows with the ledger (the readiness read of every open item), and why a ledger written faster than a cold `next` takes to compute serves every call cold. The benchmark is `cargo test --release --test next_profile -- --ignored --nocapture --test-threads=1`.
- Close conditions distinguish **met**, **waiting**, and **stuck as things stand** (ledger #4830). The condition's three faces show its state and classify each gap. `…:condition:use:close:stuck` (Exists, `read:`) checks the state, the doctor lists open stuck items with a remedy, and the inventory counts them in one snapshot per ledger. The close guard, override and `next` are unchanged.
- **Upgrade:** No migration or stored data changes. A JSON reader can ignore the additive state and missing-row fields. A 0.27.7 reader of the same store still checks the close condition but does not show its state or classes. Versions before 0.27.6 still ignore the condition when closing, as noted below.
- Vocabulary 0.27.8, new terms only: `ledger:conditionState`, `ledger:missingClass`, `ledger:conditionStuckCount`, `ledger:ExclusionCount`, `ledger:exclusionCount`, and `ledger:exclusionSize`. Redeploy `/ns/ledger` when releasing.

## 0.27.7

- Revisit dates, part 2 (ledger #4935, the rest of `docs/design/deferred-revisit.md`). **A revisit condition:** the condition Sink takes `when=revisit` (stored as `ledger:revisitWhen`, `{item}:condition:revisit:{ulid}`) with the close condition's linked-item requirement and no new variant; a requirement naming principals is refused, since the acknowledgment resource answers to the close condition only. It is declared on a deferred item only and a resume removes it with the date. `item:{id}:condition:use:revisit:met` answers `true` or `false`, and refuses with `Conflict` a condition that cannot be checked; the condition Source takes `when=revisit` and says met, not met (and what is missing) or cannot be checked, and why. **`deferred=triggered`** on `items` and `count` lists open deferred items whose revisit condition holds now, evaluated on read from the ledger's own graph; `deferred=uncheckable` now also lists a condition that cannot be checked (two conditions, no requirements, a kind the host does not register, over the bound), which is never triggered. Nothing resumes an item, and `next` does not evaluate the condition. **`urn:iki:ledger:{ledger}:item:{id}:revisit`:** Source (`read:`) says whether the item is deferred, its date or `no date`, and its condition's signal, in words or JSON; Sink (`write:`, the date as `content=YYYY-MM-DD`, the name every pipeline-fed Sink takes) replaces the date and Delete (`write:`) removes it, on a deferred item. **Item faces:** a deferred item's plain detail has a `revisit:` line and its JSON document a `revisit` member; every other item's faces are unchanged. **Fixes:** `if_revisit_by=none` on an item that is not deferred but still holds an older host's date now succeeds (the date is ignored, as the vocabulary says) instead of answering `Conflict`; the `REVISIT_CALENDAR_DATE` const no longer takes `filter_clauses`'s doc comment. The refusal of an unknown `when=` or `{use}` now names `revisit` too. **From the review of PR 183:** a fresh deferral of an item that is not deferred removes a revisit condition an older host left behind when it resumed the item by retracting only `ledger:deferred` (a clause of the same update, as the date is cleared), so the new deferral no longer comes back triggered; a repeated deferral of a deferred item keeps its condition. The `:revisit` JSON face ignores a leftover date or condition on an item that is not deferred (`"condition": null`), as its plain face does. The `:revisit` JSON face takes the item document's shape: `revisit_by` is the one date or `null`, and `dates` holds every stored value (it was an array in `revisit_by`). **Upgrade:** nothing stored changes shape; items without a revisit condition read as before.

- Revisit dates on deferred items (ledger #4916, first part of `docs/design/deferred-revisit.md`). `defer` takes `revisit_by=YYYY-MM-DD` (an `xsd:date`, refused with `InvalidArgument` naming `revisit_by` when malformed); a supplied date replaces the earlier one, an omitted one keeps it, and a resume clears it. `if_revisit_by=none|YYYY-MM-DD` makes the write a compare-and-set, a clause of the write's own update: when the stored date differs the write is refused with `Conflict` naming the stored date (or `none`) and the expected one, and nothing is written, not even the event. `items` and `count` take `deferred=due as_of=YYYY-MM-DD` (open deferred items with one valid date on or before `as_of`; the ledger reads no clock and a due item is never resumed), `deferred=undated` and `deferred=uncheckable` (a date that is not exactly one valid date). Review modes refuse a `status` other than open. A fresh deferral of an item that is not deferred, with no `revisit_by=`, clears a date an older host left when it resumed the item, so the item reads `undated`, not `due`; a repeated deferral keeps the date. Only a real calendar date is due: a stored `2026-02-30` or `2026-13-01` is `uncheckable`. **Upgrade:** items deferred before this release have no date and read as `undated`; no stored data changes shape. `ikigai_ledger::revisit_migration::migrate` is a library function a host calls to copy each open deferred item's `## Check by: YYYY-MM-DD` body date into `revisitBy`: it is rerunnable, never edits a body, never overwrites a different stored date, and returns a report of the items it gave no date (no date, malformed, two dates, conflict). Not in this release yet: the revisit wake condition, `deferred=triggered` and the `:revisit` resource.

- The "oldest claim first" query in the README orders by `COALESCE(STR(?raised), STR(?created))`. oxigraph 0.5.14 (spareval 0.2.10) orders an `xsd:date` apart from an `xsd:dateTime`, as SPARQL 1.1 allows, so the typed form put every raised item before every hand-filed one; `tests/raised.rs` failed on any fresh resolve from 2026-12-09. **Upgrade:** a saved query that orders by `COALESCE(?raised, ?created)` should take the `STR` form; nothing stored changes.


## 0.27.6

- ⚠ **A host on an older release ignores a close condition and closes over it.** Upgrade every host that writes a ledger before the first condition is declared there: the store records no writer version, so the ledger cannot tell that another writer is older, and the operator confirms each writer by hand. The declaring write says so in its answer (`declared a close condition on #12 …; a host older than 0.27.6 writing this ledger will close it without checking`), and the doctor's `condition-closed-unmet` lists each item closed done while its condition did not hold and with no override recorded, with the remedy.
- ⚠ **`acknowledgment` is now a reserved ledger name.** A store that holds a ledger by that name makes `ikigai_ledger::condition::preflight` refuse to start, in one sentence that names the ledger and the remedy, changing nothing; it is never served under the Sink's name. Rename it before upgrading by running `ikigai_ledger::condition::RENAME_LEDGER_UPDATE` (`src/condition/rename_ledger.ru`, with `$FROM` and `$TO` filled) through `urn:iki:store:update` under root on the OLD release, against a backup: it rewrites every IRI that embeds the name, in every graph, and moves the ledger's graph, graveyard and session graph.
- ⚠ **A write shape with `sh:closed` on `ledger:StatusEvent` must list the override terms** (`ledger:overrodeCondition`, `ledger:overrideReason`, `ledger:overrodeMissing`) in `sh:ignoredProperties`: a close sent with `override=` gains them on its would-be status event.
- A declared close condition (ledger #4825, step 1 of `docs/design/close-condition.md`). `urn:iki:ledger:{ledger}:item:{id}:condition` reads (`read:`), declares (`write:`, Turtle as content, `when=close`) and removes (`write:`) what done requires: requirements over item parties (the items linked by `parent`, `related` or `blocks`, optionally only those with a label, at least `minParties`) or principal parties, each with the evidence kinds every party's part must carry. `…:condition:use:close:met` (Exists, `read:`) answers whether it holds. `close reason=done` checks it inside its own update and fails closed: refused with `Conflict` and nothing written, naming each requirement and what each party lacks. `override=<reason>` closes over an unmet condition that is `ledger:overridable` (the default), recording the condition, the reason and each missing party on the status event. Only `done` is governed. `when=ready` is refused: the ready condition is not in this release.
- `urn:iki:ledger:{ledger}:acknowledgment` (Sink, `comment:` or `write:`): a principal party's part, a comment of its own kind, counted for the verified committer only and only when the requirement lists it; `withdraw=` takes the maker's own back. `key=`, `idempotency-key=` and `epoch=` behave as on a comment.
- Evidence kinds are host configuration (`SpaceConfig::evidence_kinds`), each served at `urn:iki:ledger:evidence-kind:name:{name}`. The crate offers `github-pull`, `github-commit` and `github-actions-run` (`condition::shipped_evidence_kinds`), registered by no host by default. ⚠ The ledger checks who acknowledged and the FORM of the evidence, never what the evidence says: a CI run's IRI does not say the run passed.
- The doctor gains `condition-closed-unmet`, `condition-unknown-kind` and `condition-empty`, each with a remedy line. They run, and are named in `checked:`, only on a ledger that holds a condition, so every other ledger's doctor reads as before.
- The missing query is published as `src/condition/missing.rq` (`condition::MISSING_QUERY`), with the read that finds the lists it names, `src/condition/lists.rq` (`condition::LISTS_QUERY`), and a test holds the two to the endpoint's answer over a randomized corpus.
- A condition costs in proportion to its item and its parties, never the ledger: the close's check, the declare, the re-declare and the remove name every IRI they read in `VALUES` lists read first, so the store's scoped copy holds the item, its condition and its parties. Measured, a checked close copies 18 quads plus 10 for each item party beyond a plain close, whatever else the ledger holds (`tests/close_condition_at_scale.rs`): the store's default copy bound of 250,000 quads would allow about 25,000 parties, but the check lists the parties in its own text, about 934 bytes each, so the store's query-size limit (`MAX_SPARQL_BYTES`, 1 MiB) binds first, at 1,100 parties, and a checked close holds the store's write for longer than in proportion to its parties (0.1 s to 0.4 s at 100, 0.6 s to 1.6 s at 200, 4.4 s to 6.2 s at 600, 7 s to 19 s from 1,000; measured in a release build, two runs, `tests/close_condition_query_bound.rs`). ⚠ **So a condition checks up to 120 parties by default**: the ledger measures each check's text before sending it, against `SpaceConfig::condition_query_bytes` (128 KiB by default, `condition::DEFAULT_QUERY_BYTES`; at most the store's limit, `condition::MOST_QUERY_BYTES`, about 1,100 parties); past it, the item's detail says `close condition: cannot be checked, because …`, and the condition's faces, `met`, an acknowledgment and the close are refused in the ledger's own sentence, never the store's. ⚠ A raised bound past about 1,000 parties meets the store's own query time budget (5 s): the check's read (`missing.rq`, the second of its two queries) can then be refused as the store's `OverBudget`, in the store's words, and an acknowledgment, which reads before it writes, wrote nothing (measured at 1,030 and 1,070 to 1,100 parties; `met` and the close landed). Keep the default unless the store's budget is raised too. Past the host's bound the close is refused in the ledger's own sentence, naming the bound (`#12 was not closed: checking its close condition inside the close needs more than this host's bound of 2000 quads, …`), with nothing written. `ledger:ConditionShape` publishes the declaration's rules; the ledger checks the same rules in Rust, and a test holds the two to agreement.
- An item that carries a close condition gains one detail line (`close condition: not met, 1 of 2 requirements; see …`) and, in JSON, `"conditions": {"close": {"met": …}, "ready": null}`; when the condition cannot be checked, `"met": false` and `"unchecked"` says why in words. Every other item's faces are byte for byte what they were.
- Vocabulary 0.27.6, new terms only: `ledger:Condition`, `ledger:closeWhen`, `ledger:readyWhen` (reserved, not written), `ledger:Requirement`, `ledger:requires`, `ledger:partyLink`, `ledger:partyLabel`, `ledger:partyPrincipal`, `ledger:evidenceKind`, `ledger:minParties`, `ledger:overridable`, `ledger:Acknowledgment`, `ledger:acknowledges`, `ledger:withdraws`, `ledger:EvidenceKind`, `ledger:iriPattern`, `ledger:overrodeCondition`, `ledger:overrideReason`, `ledger:overrodeMissing`, `ledger:Missing`, `ledger:requirement`, `ledger:party`, `ledger:why`, `ledger:conditionHeld` (transient), `ledger:ConditionShape`, `ledger:RequirementShape`, `ledger:PartyLinkShape`, `ledger:PartyLabelShape` and `ledger:MinPartiesShape`; `ledger:editKind` gains `condition` and `uncondition`, and `ledger:evidence` may hang on an acknowledgment. Redeploy `/ns/ledger`.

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
