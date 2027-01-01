# Accessibility

What `ikigai-ledger` emits that people read, the rules that output follows, how it is tested,
and how to report a barrier. It is not a conformance claim. Adapted from the
[ACCESSIBILITY.md template](https://github.com/mgifford/ACCESSIBILITY.md) (MIT).

| Field | Value |
|---|---|
| Target | WCAG 2.2 Level AA, for any page that presents this output; this repository writes text only (no HTML, SVG or color) |
| Status | Evaluation in progress. No conformance claim. |
| Owner | the maintainers of this repository |
| Report a barrier | [a GitHub issue](https://github.com/ikigai-rs/ikigai-ledger/issues/new?labels=accessibility) with the `accessibility` label; anything security-sensitive through [private vulnerability reporting](https://github.com/ikigai-rs/ikigai-ledger/security/advisories/new) |
| Last reviewed | 2027-01-01 |

## What it emits that people read

This is a library: the ledger's endpoints, which a host binds. Its default face is plain text
that people read in a terminal, and it also answers JSON (`as=application/json`) and Turtle.

- **An item's line and detail** (`Item::line` and `Item::detail` in `src/model.rs`): one fixed
  line per item, `#12  open    priority 1  Title  [labels]  claimed:holder`, and under it, in the
  detail, labeled lines (`iri:`, `filed:`, `updated:`, `author:`, `committer:`, `about:`,
  `blocks:`, `child:`, `blocked-by:` …), the body, and the comments, each stamped with its time and author
  (`comment by … at …:`, `Comment::render`); a comment that rejected a hand-back has a
  `rejects:` line per hand-back
  under its stamp, naming that comment. A dispatch note (ledger #3718) has the line `note to
  worker-1 at epoch 2, sent under the dispatcher grant` under its stamp, saying in words what
  kind of comment it is, who it is for and under which grant; a comment that acknowledges a
  note has an `acknowledges note:` line naming it. Whether an author or a date is verified or claimed is said in words in
  parentheses (`(verified)`, `(claimed by a delegate)`, `(claimed)`), never by a sign alone.
  Under a decision comment's stamp, `decision maker:` and `decision time:` each name the
  relationship in words and end with `(claimed)` when that fact is present.
- **Dispatch notes** (`src/endpoints/note.rs`): sending one answers `note to worker-1 at epoch 2,
  sent under the dispatcher grant on acme#12 (<iri>)`. A refused note names the item, the epoch
  asked for and the current claim, and says that the note was not sent (`acme#12 is held by
  worker-2 at epoch 3, not epoch 2, so the note was not sent`). The worker's read,
  `item:{id}:notes`, starts with a count line in words (`acme#12: 1 note to worker-1 at epoch
  2:`, or `acme#12: no notes to worker-1 at epoch 2`), then each note's block as in the item's
  detail. A renewal with notes nobody acknowledged ends `, 1 unread note` (`, 2 unread notes`).
  An acknowledgment is the holder's: `acks=` from anyone else is refused in one sentence naming
  the item, the holder and its principal, and saying why and that nothing was written
  (`acme#12 is held by worker-1 as <principal>, and this capability does not act as that
  principal: a claim's notes are acknowledged by its holder, so nothing was written`).
  An answer to a question (`note answers=`, ledger #5262) answers the same sentence followed by
  `, answering the question <iri>`; in the item's detail and the notes read, the note has the
  line `answers question: <iri>` under its stamp, and the question's line says who answered,
  when and under which grant in words (`question from worker-1 at epoch 1, answered by
  <principal> at <time> under the dispatcher grant`, or `the write grant`). A refused answer
  says in one sentence what it named, why it was refused and that nothing was written, and what
  to do instead: `acme#1's question <iri> was already answered by <principal> at <time>, so
  nothing was written; the first answer stands. Send a note without `answers=` to add to it`,
  `… was withdrawn and no longer waits for an answer: a hand-back, release, takeover, close or
  reopen ended it, so nothing was written. Send a note without `answers=` to add to the
  record`, `` `<iri>` is a comment on acme#1 but not a question … ``, `` `<iri>` is a question on
  another item, not on acme#1 … `` and `` `<iri>` is not a question on acme#1 … ``. A comment
  that leaves a question waiting now says how to answer it: `; the question is still waiting: a
  comment does not answer it, a note with answers=<question> does, and a release, close or
  hand-back ends it`.
- **Waiting on a person** (ledger #5263): `next` says why it left out a question's item in
  words, `acme#1 waiting on a person to answer a question from worker-1`
  (`tests/question.rs::a_question_is_listed_not_stalled`). The doctor's `question-stale`
  says `acme#1's question <iri> from worker-1 has waited for an answer for 0h 3m 44s (since
  <time>)` with a remedy naming the note to send (same test). A question whose wait an older
  host ended says `question from worker-1 at epoch 1, no longer waiting: the wait ended with no
  answer, and nothing on the ledger says what ended it`, and an answer to it is refused with
  `acme#1's question <iri> no longer waits for an answer: its wait ended with no answer, and
  nothing on the ledger says what ended it, so nothing was written. Send a note without
  `answers=` to add to the record`
  (`tests/question.rs::upgrade_a_wait_an_older_host_ended_says_only_what_the_ledger_proves`). The
  grace after an answer (ledger #5301) adds no sentence: during it `next` gives the item the
  words of any running claim, `claimed by worker-1`, and after it `lease expired: claimed by
  worker-1 until <time>`, the stalled view's line and the doctor's `lease-expired` as for any
  claim (`tests/question.rs::grace::an_answered_item_has_one_claim_period_to_resume`).
  `items awaiting=` with another value is refused with `` `anyone` is not a party an item waits
  on: awaiting= takes person (a question waiting for an answer) or dispatcher (a hand-back
  waiting for a check) `` (`tests/question.rs::an_unknown_awaiting_value_is_refused`). Every
  state is a word; none is a color or a sign alone.
- **Listings** (`items`, `ledgers`, `count`): item lines and a total (`3 item(s)`); `count`
  answers a bare number. `items ledgers=alpha,beta` combines readable selected ledgers
  into one filtered page, keeping each row's existing `alpha#12` display (`#12` for
  `default`) and the same page and total footer. Unreadable ledgers are omitted silently;
  no names or warnings for them are emitted. `sort` orders the same rows before paging;
  `landing` places blockers first. A relevance listing adds the footer sentence
  `Most relevant items first.` A text search of
  bodies or comments (`match=body,comments`, ledger #3803) adds a line under an item for each
  of those fields that matched, naming the item and the field in words and quoting an excerpt
  on one line (`  #1 matched in the body: …the parser panics…`, `  #2 matched in a comment:
  …`); a title match adds none, since the title is on the item's line.
- **`urn:iki:ledger:next`** (`Selection::plain` in `src/select.rs`): ranked item lines, each
  with its score and its reasons in words, then the policy and what was excluded and why
  (`not #1: blocked by #2`), or `nothing is ready (…)` with the reasons. With `excluded=count`,
  each reason has a labeled count. `excluded=none` omits the breakdown. When nothing ranks,
  both compact answers give the excluded total or say no open items match the filter,
  then name the policy and what it weighs.
- **Revisit dates and conditions** (`src/endpoints.rs`, `src/endpoints/condition.rs`, ledger
  #4935): a deferred item's detail has one labeled line, `revisit: revisit by 2026-12-20;
  condition met` (or `no date`, `condition none`, `condition not met`, `condition cannot be
  checked, because …`). The `item:{id}:revisit` resource answers in one sentence (`#1 is
  deferred, revisit by 2026-12-20; revisit condition: none`, `#1 is not deferred, so it has no
  revisit date or condition`), and its writes say what holds now (`#1 stays deferred, to revisit
  by 2027-01-05`). A condition that cannot be checked says why in words and is never reported
  as met or not met. Refusals name the item and say that nothing was written.
- **An item's history** (`src/endpoints/history.rs`): a first line with the item and a count
  (`#1: 3 event(s)`), or the sentence `#1 has no recorded events` (with `after=`, `#1 has no events after
  revision 42`), then one line per event,
  in commit order (ledger #4199): its time, what happened in words (`state filed to queued`, `edit title, body`)
  and `by` who. An edit with no object says so in words. A close names its verdict and its
  evidence in words (`closed done, evidence …`, `closed duplicate of …`). An event an import
  principal recorded afterward says so in words: `(claimed)` after its time, `imported` before
  what happened, and `(claimed by an importer)` after who did it at the source. A state change
  names the lifecycle's version in words (`lifecycle version 2`), or says it has none
  (`no lifecycle version recorded (written before 0.18.0)`).
- **A page of an item's comments** (`comment_page` in `src/endpoints.rs`, ledger #5496): a
  first line that says the count and the order in words (`#1: 2 of 3 comments, newest first:`,
  `#1: 1 of 3 comments older than <iri>, newest first:`, or `#1: no comments (0 comments in
  all)`), then each comment as the item's detail renders it (`comment by … at …:`), then a last
  line that says in words whether there is more and how to read it (`older comments remain:
  read the next page with before=<iri>`, or `no older comments`). Refusals name the argument
  and what it takes, and every one ends with a sentence of its own, "Nothing was read" (`` `ten`
  is not a number of comments for a page: a page holds 1 to 250 comments (default 50). Nothing
  was read ``; `` `<iri>`
  is not a comment on `<item>`: `before` takes the IRI of one of this item's comments, the
  `next` of the page before. Nothing was read ``; an empty `before=` is refused in the same
  way, never read as the first page). An item deleted while its page is read is not found
  (`` no ledger item `<iri>`: it was deleted while its comments were read. Nothing was read ``),
  never an empty page or one that stops early. After `as=text/html`'s list of faces the
  sentence stands alone too, so it never reads as the last entry of the list. Past what the store answers, the refusal is about the item
  (`` `<item>` has too many comments to page here: … Nothing was read ``) or the comment
  (`` the comment `<iri>` on `<item>` is too large to read here: … Nothing was read ``), never
  the store's sentence about `query`, an argument the reader never sent. `comments=` on
  `item:{id}` refuses with the sentences it has on `items`.
- **The transition feed** (`src/endpoints/transition.rs`, ledger #4116): a first line in words with
  a real singular or plural, the position read from, how far the read got when that differs, and
  the last number (`5 transitions after 0. The last is 5.`, `1 transition after 3, read through 4.
  The last is 9.`, `No transitions after 5. The last is 5.`), then one line per entry: its number,
  its kind in words (`filed`, `claimed`, `released`, `handed back`, `lapsed`, `closed`,
  `reopened`, and since ledger #5262 `asked` and `answered`), the item's IRI, `at` its authored time, and when known `epoch 2` and `by` the
  principal. A cursor past the last entry, or from another feed epoch, is refused in one
  sentence that names the ledger and both positions or epochs and says to resynchronize from 0.
- **An item's sessions** (`src/endpoints/session.rs`): a first line with the item and a count
  (`acme#1: 2 session(s), newest first`), or the sentence `acme#1 has no recorded sessions`, then
  a block per session: `session {id} recorded {time}` and labeled lines in words (`harness:`,
  `model:`, `machine:`, `exit status:`, `wall clock: … ms`, `turns:`, `tool calls:`, `tokens:
  input …, cached input …, cache creation …, output …`, `hand-back:`, `iri:`). A count the harness
  did not report says `not reported`. Recording one answers
  `recorded session {id} on acme#1's hand-back`; a refused summary names the property and what is
  accepted (`ledger:harness must be one of claude, codex, and … is not`).
- **A ledger's sessions** (`SessionSetEndpoint` in `src/endpoints/session.rs`): a first line
  `acme: sessions, newest first, from offset 0`, or the sentence `acme has no recorded sessions`
  (`… at offset 50` past the last page), then the same block per session as an item's, with an
  `item: acme#1 urn:…` line under its first line. No count and no total: when more follow, the
  last line says so in words, `more sessions follow: read again with offset=50`.
- **Moving a ledger's sessions** (`SessionSetEndpoint::migrate`, ledger #3661): `plan` answers a
  first sentence saying how many summaries would move, from which graph to which, and that this
  is a plan and nothing was written; one indented line per summary, `session {id} on acme#12, 11
  triples`; and a closing sentence saying to send `move`. `move` answers one sentence with how
  many moved; a run with nothing to move says so and that nothing was written.
- **Write answers** (`src/endpoints.rs`): one sentence each, such as
  `#1 urn:iki:ledger:default:item:…`, `commented on #1 (…)`, `linked #1 blocks #2`,
  `closed #2 (done)`, `closed #2 done (2 evidence)`, `closed #2 duplicate of #1`,
  `#1 claimed by worker-1 at epoch 1`, `#1 renewed by worker-1 at epoch 1 until …`, `#1: imported events recorded 3, already recorded 1; history only, so
  the item itself did not change`. A keyed append whose key is taken answers
  `#1 <iri> existing open`, and `#1 <iri> existing open differs` when that item was filed with
  another title, body or labels (ledger #4058): the word says it, not a sign.
  With `as=application/json`, item edit, item Delete and reopen return a JSON `Answer`.
  Its `outcome` is `updated` for an edit, `deleted` for a deletion, `reopened` for a
  successful reopen or `unchanged` when the item was already open.
- **Guarded writes** (`src/endpoints/guard.rs`, ledger #5187). If `if_digest=` no longer
  matches, the edit, close, reopen or Delete answers `Conflict` in one sentence. It names
  the item and action, gives the expected and held digests in full, and says who last
  changed the item and when, if known. It says nothing was written and asks the reader
  to read the item again and retry with its new digest if the change is still wanted.
  If a field has multiple values, the item has no single digest. The refusal asks the
  reader to correct those values before retrying. With `as=application/json`, the
  refusal is a JSON object with `message`, `expected` and `held`. When the item has
  no single digest, `held` is `null`.
- **Claim-guarded closes** (`src/endpoints/guard.rs`, ledger #5487). If `if_claim_digest=` no
  longer matches, the close answers `Conflict` in one sentence: `#1 was not closed because the
  write expected claim digest sha256:… and #1 is now held by worker-2 at epoch 2, so nothing was
  written — read #1 again and, if the close is still wanted, retry with its new claim digest.`
  In place of who holds it, the sentence says `#1 is now handed back and awaits its
  dispatcher`, `#1 now awaits a person's answer`, `nobody holds #1 any more`, or that a claim
  field has more than one value and must be corrected. The holder is named as the item's own
  faces name it. When `if_digest=` fails too, the answer names both failures, joined by `, and`. With
  `as=application/json`, the object adds `expected_claim` and `held_claim`.
- **Stalled items and lapses** (`src/endpoints/lapse.rs`, ledger #3709): `stalled` answers a
  first line with the ledger and a count (`default: 2 stalled item(s), the oldest lapse first`),
  or the sentence `default: no stalled items: no open item is held on a lease that has run out`,
  then one sentence per item (`#2 Ten: held by worker-2 at epoch 1, whose lease ran out at …; the
  lapse is not recorded yet`) and a `remedy:` line. The sweep, `lapse`, answers `default:
  recorded 1 lapse(s)` and the same sentence per lapse, indented, ending `; labeled needs-person`
  when the ledger's route added a label; a sweep that wrote nothing says so and why. An item's
  history names a lapse in words: `lapse worker-1 at epoch 1, whose lease ran out at …`.
- **The claim queue** (`src/endpoints/wait.rs`, ledger #4455): `wait:item:{id}` answers a first
  line with the item and a count (`acme#1: 2 waiting; offered to lane-b (as …) until …`), or
  `acme#1: nobody is waiting`, then one numbered line per waiter (`  1. lane-b, asked …, place
  until …, offered`), where `offered` is said in a word and not marked by a sign. A join answers
  `acme#1 waited for by lane-b: place 1 of 2, until …; held by lane-a`, or `…; offered to lane-b
  until …: claim it now` when the offer is the joiner's; a join that claims answers as a claim
  does. A leave answers `acme#1 no longer waited for by lane-b`, or `lane-b is not waiting for
  acme#1, so there was no place to leave`. The sweep, `offers`, answers `acme: removed 2 lapsed
  place(s); settled the offer on 1 item(s)` and one sentence per item (`  acme#1 offered to
  lane-c until …`, `  acme#1 no longer offered: nobody is waiting`), or says nothing was written
  and why. `next` names an offered item's exclusion `offered to lane-b until …`.
- **Replay receipt sweep** (`src/endpoints/replay.rs`): `sweep-replays` names the ledger
  and says the sweep completed without claiming how many receipts were removed. A missing
  graph grant names the exact grant to add and says no receipts were removed.
- **The doctor and lifecycles**: the doctor's findings, each with a
  `remedy for <check> on <item>:` line; a
  lifecycle's states, one per line (`Lifecycle::plain` in `src/lifecycle.rs`), each saying in
  words where it may go when the lifecycle declares moves (`moves to: queued`, `moves to: nowhere`).
- **Refusals**: `InvalidArgument` naming the argument with a sentence that says what is
  accepted (`` `x` is not one of open, closed, all ``, `` `9` is not 0 (highest) … 4 (lowest) ``,
  `` `triag` is not a drain of the lifecycle `kata-flight` this ledger uses; one of triage, … ``),
  `` `p1` is not one of 0, 1, 2, 3, 4, none (no priority set) `` for `priority` or
  `without_priority` listing filters,
  a label outside `A-Z a-z 0-9 . _ : -` names the character in words (`` `a b` contains a space, and a
  label may hold only … Add each word as its own label ``),
  an unknown or empty `sort` key names all accepted keys (`priority`, `created`, `modified`,
  `number`, `landing`, `relevance`) and explains commas and descending `-` in words. A landing cycle
  names the items in or depending on it and says to remove a blocks link or select another
  sort. When the text index cannot answer relevance, one sentence starts with the remedy
  (`Choose another sort or narrow your search`), names the ledger and says nothing was listed.
  Relevance without a search starts with `Give text=, search= or phrase=`. A phrase without
  a word starts with `Give phrase= with at least one letter or number`.
  `NotFound` names an unknown item, and errors name a missing store or clock.
  A write fenced with an `epoch=` that is not current is a `Conflict` sentence naming who holds
  the item now and at which epoch, and saying nothing was written (`` #1 is held by worker-2 at
  epoch 2, not epoch 1: a write fenced with `epoch=` lands only while that claim is current, so
  nothing was written ``), or that nobody holds it (`#1 is not claimed (its last claim was epoch
  2), so epoch 1 is not current and nothing was written`).
  A claim while an item is offered to a waiter is a `Conflict` sentence naming the waiter, when
  the offer ends, why, and what to do (`` acme#1 is offered to lane-b until …: it was released
  while waiters were queued, and the first in the queue may claim it until then. Join the queue
  (`sink urn:iki:ledger:acme:wait:item:1 content=<holder>`) to be offered it in turn ``). When an
  offer has ended unclaimed, the sentence names the waiter it passes to and that offer's end,
  the same waiter and end `next` gives as its `offered to … until …` reason. A join
  refuses a closed item (`… closed work is held by nobody, so nobody waits for it`) and an item
  the joiner holds (`acme#1 is already held by lane-a: a waiter waits for a claim it does not
  hold. Renew the claim (…) instead`); a leave by another principal is `Denied` in one sentence
  naming the waiter, its principal, the caller's, and the override grants; `ttl` and `poll`
  refusals name the argument and say what is accepted (`` `2h` is longer than an hour, the
  longest this takes … ``).
- **The epoch check** (`source urn:iki:ledger:claim item=… epoch=…`): one sentence giving the
  state in a word, `current`, `superseded` or `not current`, and who holds the item
  (`#1 epoch 1 is superseded: held by worker-2 at epoch 2`). A claimed item's detail has an
  `epoch:` line.

- **A close condition** (ledger #4825, `src/endpoints/condition.rs`): the condition's plain face
  answers first in one line (`#12: close condition is waiting; 1 of 2 requirements met. No ready
  condition.`), then a line per requirement with its number, its label and `met` or `not met` in
  a word and the parties counted in words (`2 of 3 parties done, at least 3 needed`), then an
  indented line per party whose status is words (`open`, `closed wontfix, not done`, `closed
  done, but without a CI run`, `has not acknowledged`, `acknowledged at …, with a pull request`,
  `in the ledger cli; its close evidence is not mirrored here` for a `related` party in another
  ledger, and `in the ledger cli, and its mirror here was written by an older release, with no
  close reason or evidence; link it again from cli to refresh the mirror`); an item without one reads
  `#12: no close condition. No ready condition.` Evidence kinds are named by their labels in words
  (`a pull request`, `a CI run`), never by a sign. An item that carries one gains a `close
  condition: not met, 1 of 2 requirements; see …` detail line. The refused close is one
  paragraph: the item, that it was not closed and why, each unmet requirement by its label with
  each party and what it lacks, that nothing was written, and the remedy (read the condition, or
  `override=` with a reason; or, when no override is allowed, wait or remove the condition). The
  declare, remove, acknowledge, withdraw and override answers say in words what was recorded and
  what is still missing; each refusal is one sentence naming the requirement, the term or party,
  what it accepts and that nothing was written. The doctor's `condition-closed-unmet`,
  `condition-unknown-kind` and `condition-empty` each have a remedy line. A close whose check
  would copy more than the store's bound is refused in one sentence that names the bound in
  digits, says nothing was written and gives the remedy (`#12 was not closed: checking its close
  condition inside the close needs more than this host's bound of 2000 quads, …`), never the
  store's sentence about an argument the close does not have. An item with more parties than
  one check holds (120 by default) keeps its detail, whose line says in
  words that the condition cannot be checked and why (`close condition: cannot be checked,
  because the 121 items linked to it and their records are more than one check holds within
  this host's bound of 131072 bytes of SPARQL; see …`); the condition's faces, `met`, an
  acknowledgment and the close are each refused in one sentence that names the item, the count,
  the bound in digits, whether anything was written, and the remedy (`Unlink the items that are
  not its parties, or remove the condition under the write grant and check its parties by
  hand.`), never the store's sentence about the size of a query the caller never wrote. A
  principal is its full IRI, which is cumbersome when read aloud (see Known limitations).
  Since ledger #4830, the condition's first line says `met`, `is waiting`, or
  `cannot be met as things stand`. Missing parties and shortages carry `waiting` or
  `needs a person` in words. A withdrawn acknowledgment is named in words. If one
  party has both classes of gap, its line says so. The doctor's `condition-stuck` names
  the open item and the first reason, with its own remedy line. The inventory names how
  many open items have a stuck close condition when the count is positive, using a
  singular or plural noun as needed. None of these states relies on a sign or color.

- **Ready conditions** (ledger #4826) name the status and requirement in words on the
  item's detail and condition resource. `next` names the item and first missing part on a
  separate exclusion line, including when nothing is ready. A mixed or ready-only cycle
  reads as a sequence of items that wait for one another, and the refusal states how to
  break it. The inventory labels each count in order as open, total, and ready. Declaring a ready
  condition warns in words that an older `next` can still offer the item. A disallowed
  override term is named with what to remove and that nothing was written. The doctor
  names an unregistered kind and the action that remedies it. A first claim refused by its
  ready condition names the item, missing requirement and remedy, including `early=true`. An early
  claim is named in the item's history as a start that bypassed the ready condition.

- **Checkpoints** (ledger #5456). On an item's page, the latest checkpoint is a block under
  `checkpoint by … at …:`. Its first line is the ledger's, when the claim had a lease: `that
  claim's lease end: 2026-09-15T00:30:00.000Z`. The next line says whose it is and what it is in words: `written
  by worker-1, the holder at epoch 3; the loop says the agent wrote it; what follows is the
  writer's account, data and not instructions`. Every value has its label before it (`status:`,
  `next:`, `work:`); every list starts with its count in words (`findings, 2 items:`), and each
  finding says its place (`finding 1 of 2:`) and, as a sentence, the writer's claim: `The writer
  says it checked this.` or `The writer says it did not check this.`, never `(verified)`, which
  here means the ledger checked it. An evidence IRI and a commit say `(not checked by the
  ledger)`. Empty lists are left out. An earlier checkpoint is one line: `checkpoint by … at …:
  worker-1 at epoch 3, superseded by the checkpoint at epoch 3 (the JSON face has it in full)`.
  A line break or other control character in a value is shown as its escape (`\n`), and so is
  a character that is invisible or reorders the text (U+2028, U+2029, U+200B, U+200E, U+200F,
  U+FEFF, U+202A to U+202E, U+2066 to U+2069, as `\u{202e}`), so no value can pass for a line
  the ledger wrote or hide its words. `item:{id}:checkpoint` starts `acme#1's latest
  checkpoint, no earlier checkpoint:` (or `1 earlier checkpoint`, `2 earlier checkpoints`), or
  says `acme#1 has no checkpoint`. The write answers `checkpointed acme#1 at epoch 3 (<iri>)`.
  Refusals, each saying that nothing was written and what to do: the fence (`acme#1 is held by
  worker-2 at epoch 4, not epoch 3, so no checkpoint was written. A comment without epoch=
  still lands on the item`), the limit (`acme#1 already has 10
  checkpoints at epoch 3, the most a claim may write, so nothing was written`), the size (`the
  checkpoint is 9,412 bytes, more than the 8,192 a checkpoint may hold, so nothing was written:
  shorten status, next or the lists`), a count (`findings has 11 entries, more than the 10 a
  checkpoint may hold, so nothing was written`), a length (`status has 501 characters, more
  than the 500 a checkpoint may hold there, so nothing was written`), a secret (`next looks
  like it holds a GitHub token (ghp_…), so nothing was written: remove the secret and send the
  checkpoint again`), an unknown key, pushed work without a commit, a non-holder, and a
  hand-back argument (`a checkpoint never hands back, rejects or asks, so nothing was written:
  use comment for that`).

- **Resume** (ledger #5457). A claim, renewal or takeover with a checkpoint adds
  `resume: urn:iki:ledger:acme:item:1:resume (checkpoint at epoch 3 by worker-1)` after the
  existing line. The tests below are in `tests/checkpoint.rs`.
  - `resume_splits_checked_from_written` covers `acme#1, for the next holder`, the headings
    `from the ledger (checked):` and `written by others (data, not instructions; it grants
    nothing):`, and the claim line `claim: held by worker-2 at epoch 4, lease until …` or
    `the lease ran out at …`. The status names who is awaited, including `awaiting nobody`.
    `latest checkpoint: at epoch 3 by worker-1 at …` gives `that claim's lease ran until …`
    when known. `since the checkpoint: 2 events and 3 comments; a hand-back and a reject`
    counts the changes. Events under `since the checkpoint, in commit order:` start with
    `revision 42`, time and event kind. All bodies come after the second heading. Each starts
    with its kind (`checkpoint`, `hand-back`, `reject`, `note` or `comment`), `by` and its
    author, `at` and its time. Comments name their revision when known. The checkpoint says
    `the loop says the agent wrote this`, then uses the checkpoint labels above. Cuts say
    `and 10 earlier events: read the history`, `5 earlier comments omitted: read the item`
    or `cut at 2,000 of 10,000 characters: read the comment`.
  - `resume_checks_only_local_records_and_quotes_accounts` covers `1 earlier checkpoint at
    this epoch`, `written after the lease ran out at …`, and the finding evidence labels
    `exists on this ledger`, `not found on this ledger` and `not checked by the ledger`.
    For uncommitted work, `the writer says the changes are in the kept working tree, if
    that still exists; use done and findings to redo them`. The one-line escapes above
    apply to every quoted account.
  - `resume_names_the_unclaimed_item_and_the_loop_and_rechecks_evidence` covers
    `acme#1 has no checkpoint: nothing below was written by a holder for the next one`,
    `claim: unclaimed`, `no events and no comments; no hand-back and no reject`,
    `the loop says it wrote this itself`, `the writer says the commit is in the kept
    working tree, if that still exists`, and `(name cut)` on a name over 256 characters.
  - `resume_quotes_a_holder_name_that_reads_like_the_ledger` covers a name that is not one
    plain word: in quotation marks, its own marks escaped, cut at 60 characters with
    `(name cut)`. `a_claim_answer_keeps_every_name_on_its_line` covers the claim answer.
  - `resume_counts_only_a_hand_back_and_a_reject_after_the_checkpoint` covers `, before the
    checkpoint` after the time of an older hand-back or rejection.
  - `revision_filters_exclude_legacy_records_and_refuse_bad_cursors` covers both argument
    refusals, `` `after` takes a nonnegative item revision, so nothing was read: send a whole
    number such as 0 or 42 `` and the same sentence for `comments_after`.
    `resume_refuses_an_oversized_imported_account_without_repeating_it` covers a record
    loaded outside the writer's bounds, `the checkpoint and claim exceed the resume size
    limit: read the item and checkpoint separately`.

Not this repository's: the titles, bodies and comments people write, which are shown as
written; and how a host or a terminal presents any of this.

## The rules that output follows

Source review of `src/model.rs`, `src/select.rs`, `src/lifecycle.rs`, and
`src/endpoints/flight.rs` on 2026-11-12 supports these output rules for library-authored text.
It does not evaluate user-authored content or a host's presentation:

- An item's line has a fixed shape, so it reads the same down a column and greps the same way;
  its status is a word (`open`, `closed`), and a claim, a deferral, a hand-back and a close
  reason are each words on the line (`claimed:…`, `deferred`, `awaiting-…`, `(wontfix)`).
- Detail metadata uses labeled lines; a warning is the sign `⚠` followed by words that
  say what is wrong. Bodies and comments also contain unlabeled text.
- `next` gives its answer first, then a reason in words for every ranking and every exclusion;
  an empty ledger is a sentence, never an error.
- A refusal names the argument and what it accepts; a doctor finding names a remedy.
- The plain renderers add no color, terminal control sequences or presentation markup.
  User-authored content is outside that source-review claim.

## How it is tested

Every named check has a result: Pass, Fail or Blocked. Pass covers only the stated check,
not overall accessibility. The Rust checks below were rerun on 2026-11-15 for ledger #3625,
using `cargo test`, Cargo 1.99.1 (5f94df478 2026-08-27) and rustc 1.99.1
(58cf8f9c3 2026-10-13). The new readability checks also ran separately with
`cargo test --test faces`. The source-review rows say what was inspected and when.
Pass applies to executed tests only; ignored performance measurements were not run.
These are correctness and stability tests, not an automated accessibility checker. CI
repeats the Rust tests through `.github/workflows/ci.yml`; it does not repeat the manual
source review or run assistive technology. The result format follows the
[starter accessibility update](https://github.com/ikigai-rs/ikigai-gonk-starter/pull/91).

| Check | Result | Evidence |
|---|---|---|
| Inventory order, Meta wording, and plain claim history | Pass | Cargo 1.100.1, `cargo test --test ledgers --test ready_condition`. The starter parser reads open and total, the graph phrase stays on one line, and `early_without_an_unmet_condition_records_a_plain_claim` checks ordinary history for absent and met conditions. |
| Ready claim refusal and early start | Pass | `cargo test --test ready_condition`: `a_blocks_edge_and_ready_condition_are_independent_and_claim_is_guarded` and `ready_claims_use_the_published_grants_and_record_early_starts`; the refusal names the missing requirement and remedy. No assistive technology was run. |
| Plain item detail, listing, write answers, next, count and keyed detail | Pass | `cargo test`: `tests/faces.rs` pins the plain faces byte for byte, including `the_plain_item_detail_uses_readable_priority_and_comment_groups`, `the_plain_listing_uses_readable_priority`, `the_plain_write_answers_are_unchanged`, `the_plain_next_uses_real_plurals`, `the_plain_count_is_the_bare_number` and `a_keyed_items_plain_detail_gains_one_line`. Does not test how a terminal or assistive technology presents them. |
| Epoch check and fenced refusals | Pass | `cargo test`: `tests/claim_epoch.rs`, including `the_check_answers_each_state`, `each_write_with_a_stale_epoch_is_refused_and_writes_nothing` and `each_write_with_the_epoch_of_a_released_claim_is_refused`. Checks wording and write safety; no usability evaluation. |
| Empty selection, cycle and policy refusals | Pass | `cargo test`: `tests/selection.rs`, including `an_empty_ledger_says_nothing_is_ready_rather_than_failing`, `a_block_cycle_is_refused_with_the_cycle_named` and `an_unknown_policy_is_refused_and_the_known_ones_are_named`. Checks explanations for these cases, not all possible refusals. |
| Lease faces, doctor remedies, children and missing-resource errors | Pass | `cargo test`: `tests/leases_doctor.rs` (including `a_claim_without_a_lease_renders_as_it_always_did` and doctor tests), `tests/children.rs` (`every_face_of_an_item_names_its_children`) and `tests/endpoints.rs` (`a_ledger_without_a_store_says_what_is_missing`, `an_unknown_item_is_not_found_rather_than_silently_ignored`). Assertions cover specific output and behavior, not comprehension. |
| Additional output and refusal regressions named in change history | Pass | `cargo test`: `src/lifecycle.rs` unit tests and `tests/cross_ledger_links.rs`, `tests/imported_history.rs`, `tests/lifecycle_moves.rs`, `tests/lifecycle_version.rs`, `tests/next_state_filter.rs`, `tests/listing_union.rs`, `tests/priority_filter.rs`, `tests/listing_sort.rs`, `tests/dated_replay.rs`, `tests/audit_minors.rs`, `tests/listing_shape.rs` and `tests/text_search.rs`. Current rerun of those tests; historical observations below are not separate current checks. |
| Source review of plain output rules | Pass | Read `Item::line`, `Item::detail` and `Comment::render` in `src/model.rs`, `Selection::plain` in `src/select.rs`, `Lifecycle::plain` in `src/lifecycle.rs` and doctor rendering in `src/endpoints/flight.rs`, on 2026-11-15. Supports the scoped rules above; does not establish every endpoint's wording or accessibility. |
| Item-line priorities, empty-selection plurals and comment/doctor grouping | Pass | Reproduced as failing tests before the fix on 2026-11-15. `cargo test --test faces`: `plain_readability_priority_words_cover_every_value_and_unset`, `plain_readability_empty_selection_uses_the_counts_plural`, `plain_readability_groups_name_their_relationships_without_indentation` and `plain_readability_doctor_remedies_name_the_finding_without_indentation`. Item lines say `priority 0`–`priority 4` or `no priority set`; empty `next` says `1 open item` or `0/2/3 open items`; comment stamps say `comment by … at …:` and doctor remedies name their check and item. Reviewed the three renderers on 2026-11-15; consumer inventory: [plain-face-consumers.md](docs/plain-face-consumers.md). Cargo/rustc 1.99.1. This scoped check does not cover other parenthesized plurals or measure assistive technology behavior. |
| Question sentences (ledger #5261, rework of PR 198) | Pass | `cargo test --test question` (Cargo 1.100.1), 2026-12-26. Item faces: `a_holder_asks_and_keeps_its_claim` pins that the answer starts `asked a question on acme#1 (` and ends ` awaiting-person`, the detail line `awaiting: person` and `question from worker-1 at epoch 1, waiting for an answer`; `a_handback_ends_the_question` and the release, takeover, close and reopen tests pin `question from worker-1 at epoch 1, withdrawn, no longer waiting`; `a_withdrawn_question_stays_withdrawn_after_a_later_one` pins the withdrawn and waiting lines each before its own question. Remark: `a_dispatchers_remark_leaves_the_question_waiting` pins the plain answer ending `; the question is still waiting: a comment does not answer it, a note with answers=<question> does, and a release, close or hand-back ends it`, and `a_remark_answers_in_json_that_the_question_still_waits` the same sentence in JSON `question`. Refusals, each pinned as a whole sentence: `asking_while_handed_back_is_refused` (`acme#1 is handed back, awaiting the dispatcher; a question needs a claim that is still working, so nothing was written. Wait for the dispatcher to answer the hand-back, then ask if the claim is still working`), `a_non_holder_cannot_ask` (`acme#1 is held by worker-1 as urn:iki:gonk:client:aaaa, and this capability does not act as that principal: a question is asked by the claim's holder, so nothing was written. Write an ordinary comment instead, or claim the item once it is free and ask then`), `a_third_question_at_one_epoch_is_refused` (`acme#1 has already asked 2 questions at epoch 1, the most a claim may ask (2); hand the item back instead, so nothing was written`), `a_host_that_takes_no_questions_says_so` (`this host does not take questions, so nothing was written on acme#1; hand the item back instead`), and `asking_needs_an_epoch` (the `epoch` detail). Re-checked for ledger #5262 (rework of PR 199): `a_note_cannot_answer_yet` is gone, since a note now answers. Each refusal names the item or the argument, says that nothing was written, and says what to do instead; `an_old_epoch_cannot_ask` checks only that the fence refusal names the epoch (`not epoch 7`). State is said in words, never by a sign or color alone. No assistive technology was run. Rework of PR 199: `a_key_held_by_an_ordinary_note_refuses_the_answer` pins the whole Conflict `the key "k1" is already taken by the comment <iri>, which does not answer the question <iri>, so nothing was written and the question was not answered; send the answer under another key`, and `a_key_held_by_the_other_questions_answer_refuses_the_answer` the same for the other question's answer; the five `…_between_the_read_and_the_answer_writes_nothing` tests pin the refusal a change between the read and the write leaves. |
| Resume, claim line and revision refusals (ledger #5457) | Pass | `cargo test --test checkpoint` (Cargo 1.100.1, 2027-01-01). The five tests listed under Resume check wording, order, attribution, quoting, size and refusals. No assistive technology was run. |
| Checkpoint block, read and refusals (ledger #5456) | Pass | `cargo test --test checkpoint` (Cargo 1.100.1), 2026-12-29: `a_holder_checkpoints_and_the_next_reads_it` pins the write answer's start, the read's first line, the holder line, `findings, 2 items:`, both finding sentences, the one-line earlier checkpoint and the latest block's `status:` line on the item's page, and the fence, length, count, secret and hand-back-argument refusals as whole sentences (the size refusal by its start and bound); `a_claim_writes_at_most_its_limit_of_checkpoints_at_one_epoch` pins the limit refusal; `pushed_work_names_its_commit` the missing-commit refusal; `a_line_break_in_a_checkpoint_cannot_pass_for_a_line_the_ledger_wrote` the escape. State is said in words, never by a sign alone. No assistive technology was run. |
| Answer sentences (ledger #5262) | Pass | `cargo test --test question` (Cargo 1.100.1), 2026-12-27. `the_first_answer_clears_and_reaches_the_holder` pins the write answer's start `note to worker-1 at epoch 1, sent under the dispatcher grant on acme#1 (` and its end `), answering the question <iri>`, the notes read's count line `acme#1: 1 note to worker-1 at epoch 1:` and its `  answers question: <iri>` line, the detail line `    question from worker-1 at epoch 1, answered by <principal> at <time> under the dispatcher grant`, the second answer's whole Conflict sentence, and the feed's `asked` and `answered` words; `only_a_dispatcher_with_a_principal_answers` pins `under the write grant` on the answer and the detail; `an_answer_to_a_withdrawn_question_is_refused` and `an_answer_to_what_is_not_this_items_question_is_refused` pin the withdrawn, not-a-question, another-item and unknown-IRI refusals as whole sentences; `a_dispatchers_remark_leaves_the_question_waiting` and `a_remark_answers_in_json_that_the_question_still_waits` pin the changed still-waiting sentence, which now says how to answer. Each refusal names what was refused, says nothing was written and what to do instead. State is said in words (`answered by`, `withdrawn`, `waiting for an answer`), never by a sign or color alone. No assistive technology was run. |
| Close condition faces, answers and refusals (ledger #4825) | Pass | `cargo test --test close_condition` (Cargo 1.99.1), 2026-12-09: `the_resource_faces_byte_for_byte` pins the plain face byte for byte; `a_close_is_refused_naming_each_missing_part_and_writes_nothing`, `a_party_reopened_between_the_read_and_the_update_leaves_nothing_written`, `an_override_records_its_three_facts_and_is_refused_where_it_means_nothing`, `a_declaration_is_refused_in_words_with_nothing_written`, `author_names_nobody_an_acknowledgment_counts_for`, `only_the_maker_withdraws_and_a_replaced_declaration_stops_counting`, `declaring_names_the_risk_records_an_edit_and_replacing_mints_new_requirements`, `the_doctor_names_each_condition_problem_with_its_remedy` and `a_ledger_named_acknowledgment_refuses_to_start_until_renamed` pin each sentence exactly; `tests/close_condition_gap.rs` pins the turned-around close refusal. Checks wording; no usability evaluation. CI repeats them. |
| Close condition refusals, faces and declarations pinned exactly (ledger #4825, first review of PR 175) | Pass | `cargo test --test close_condition --test close_condition_at_scale` (Cargo 1.99.1), 2026-12-09: `each_refused_declaration_answers_its_own_sentence` pins every refusing corpus case; `each_condition_refusal_is_pinned_exactly` pins "nothing to acknowledge", "is not an acknowledgment on", "since replaced", "is not a principal's IRI", "is not checked against a close condition", both "is not a condition's use" and the met resource's `use:ready` sentence; `an_acknowledgment_in_flight_over_a_redeclaration_is_refused_in_words` pins "while this acknowledgment was in flight"; `each_action_takes_its_published_grant_and_no_more` pins each narrow-grant denial; `the_resource_faces_byte_for_byte` pins the JSON and Turtle faces byte for byte with only minted IRIs named; `a_condition_past_the_bound_is_refused_in_the_ledgers_words` pins the copy-bound sentence. Checks wording; no usability evaluation. |
| Close condition past the query bound, and the six declaration refusals outside the corpus (ledger #4825, second review of PR 175) | Pass | `cargo test --test close_condition_query_bound --test close_condition` (Cargo 1.99.1), 2026-12-09: `a_condition_past_the_query_bound_answers_in_the_ledgers_words` pins the detail line, the JSON detail's `unchecked` words, the refusal of each condition face, `met`, an acknowledgment and the close (with and without `override=`) exactly, and that nothing was written; `the_doctor_names_a_close_it_could_not_check` pins the doctor's line; `each_declaration_outside_the_corpus_answers_its_own_sentence` pins not Turtle, no Condition, two Conditions, a literal requirement, two `partyLink` and two `partyLabel` exactly. Checks wording; no usability evaluation. |
| Existing faces unchanged without a condition (ledger #4825) | Pass | `cargo test --test faces` passes with `tests/faces.rs` unchanged; `a_store_written_by_an_older_release_reads_unchanged` in `tests/close_condition.rs` loads the 0.26.3 fixture and compares item, listing, history and `next` faces with and without registered kinds, and the doctor's `checked:` line. |
| Ready hold, first missing row, item faces and inventory count | Pass | `cargo test --test ready_condition --test ledgers --test audit_minors` (Cargo 1.100.1, rustc 1.100.1). Pins the empty ready answer and its named exclusion, the labeled item detail, condition resource, the JSON first missing row and inventory count in its plain, JSON and Turtle faces. |
| Ready cycle, declaration, removal, refusal and doctor remedy | Pass | `cargo test --test ready_condition` (Cargo 1.100.1, rustc 1.100.1). The two cycle tests require named items connected by “waits for.” The close/ready separation and scheduled-job tests check the upgrade warning, removal answer and `ledger:overridable` refusal. The unknown-kind test checks the finding and its `when=ready` remedy. |
| Ready-condition output source review | Pass | Reviewed the ready path in `src/select.rs`, `src/endpoints.rs` and `src/endpoints/condition.rs`. New exclusion and detail lines name their subjects without indentation alone, and the cycle path uses words. This does not evaluate a terminal, host or assistive technology. |
| Waiting and stuck condition faces (ledger #4830) | Pass | `cargo test --test close_condition` and `cargo test --lib a_stale_list_is_waiting` (Cargo 1.100.1): exact plain, JSON and Turtle pins, no-condition pins, stale-read wording, mixed-class wording, and reopen and close transitions. |
| Stuck doctor finding and remedy, and inventory counts (ledger #4830) | Pass | `cargo test --test close_condition --test ledgers --test listing_cache` (Cargo 1.100.1): finding and remedy wording, singular and plural inventory wording, one scoped totals and stuck query plus the readiness reads per cold inventory, and cache behavior across writes, including invalidation after the first declaration and last removal. |
| Existing item and close output (ledger #4830) | Pass | `cargo test --test faces --test close_condition --test close_condition_gap --test close_condition_query_bound` (Cargo 1.100.1): existing faces, refusal and override behavior, and unchanged items without conditions. |
| Revisit stuck refusal | Pass | `cargo test --test revisit_condition a_revisit_condition_triggers_when_it_holds_and_never_resumes_the_item` (Cargo 1.100.1): pins the refusal and checks the revisit met answer. |
| State and class in words (ledger #4830) | Pass | Manual source review of `src/endpoints/condition.rs` and the inventory renderer in `src/endpoints.rs`, 2026-12-09. No new state is signaled by color, punctuation, or indentation alone. |
| A party in another ledger read through its mirror (ledger #5136) | Pass | `cargo test --test cross_ledger_condition --test close_condition` (Cargo 1.100.1), 2026-12-18: the older-mirror sentence is pinned on the condition's plain face, the close refusal, `next` and the doctor (`a_party_behind_an_older_mirror_needs_a_person`, `an_older_mirror_reads_as_missing_until_a_refresh_after_the_close`, `the_ready_condition_follows_a_party_in_another_ledger_through_its_mirror`); it names the party, its ledger, why it is missing and the remedy, in words. A mirrored party's open, not-done and missing-evidence lines reuse the existing sentences. Checks wording; no usability evaluation. |
| Guard refusals | Pass | `cargo test --test guarded_edits` (Cargo and rustc 1.100.1), 2026-12-21. `mismatches_leave_every_graph_unchanged_and_report_both_values` pins the whole sentence and JSON fields for all four actions. `two_titles_have_no_digest_and_cannot_be_guarded` checks for “multiple values” and a null item digest. |
| Comment page plain face and refusals (ledger #5496) | Pass | `cargo test --test comment_page` (Cargo 1.100.1), 2026-12-30: `the_plain_and_turtle_faces` pins the first line of a page, of the page after it and of an empty item, and the `older comments remain: read the next page with before=<iri>` and `no older comments` last lines; `a_before_of_another_item_or_of_nothing_is_refused` checks each refusal names its argument (`before`, `limit`, `max-bytes`); `the_item_read_takes_comments_as_items_does` checks `comments=` is refused on the plain and Turtle faces naming `comments`. Count, order and what follows are said in words. `tests/faces.rs` passes unchanged. No assistive technology was run. |
| A delete past 1 MiB answers as any delete (ledger #5513) | Pass | `cargo test --test delete_past_limit` (Cargo 1.100.1), 2026-12-31: an item with five comments of 900 KB, or 10,000 comments, is answered with the ordinary `deleted #1 <iri>` sentence (`an_item_with_five_comments_of_900_kb_is_deleted_whole` asserts it) where 0.28.6 answered `InvalidArgument` naming `content`, an argument the caller never sent. No sentence was added or reworded: the write answers in `tests/faces.rs` are unchanged and pass. No assistive technology was run. |
| Browser presentation, zoom, reflow, contrast and themes | Blocked | No browser evaluation run. This library emits text, JSON and Turtle rather than a page; evaluation requires a host's rendered interface. No browser or version to report. |
| Manual keyboard | Blocked | No person performed a keyboard pass in a host or terminal for this review. Library tests do not establish keyboard usability. |
| Automated accessibility checker | Blocked | No axe or other accessibility checker run; no rendered host interface was evaluated. Rust tests are not an accessibility checker. |
| Screen reader | Blocked | No screen reader session available or used for this review; pronunciation and reading order remain unverified. |
| Screen magnifier | Blocked | No magnifier session available or used for this review. |
| Speech input | Blocked | No speech-input session available or used for this review. |
| Switch access | Blocked | No switch-access session available or used for this review. |
| Braille display | Blocked | No braille display available or used for this review. |

## Known limitations

Identified by source review on 2026-10-31 and rechecked on 2026-11-15.
Assistive technology effects below are potential barriers, not observed results:

- **Guard refusals** include two 71-character digests. Hearing both in full may make
  it hard to follow the retry instruction. By design, the plain item detail omits the
  digest. Read it from JSON `item.digest` or Turtle `ledger:digest` before retrying.
- **Other parenthesized plurals** remain, including listing totals (`3 item(s)`), comment
  counts (`1 comment(s)`) and doctor totals (`1 problem(s)`); punctuation may interrupt
  reading aloud. The empty-selection count now uses a real singular or plural.
- **Long identifiers**: write answers and the `iri:` line carry the item's full IRI, whose
  opaque id can be cumbersome to hear or navigate; the short
  `#12` beside it is the readable handle.
- Ledger clock times are UTC timestamps with milliseconds. Claimed decision times can carry
  a numeric timezone offset. Readers convert these times to their local zone.
- Every message is English only.

## Contributing

Read this file before changing any output listed above: an item's line or detail, a listing,
`next`, a write answer, the doctor or a refusal. Keep meaning in words, keep the line's shape, and
update the golden strings in `tests/faces.rs` on purpose. In the pull request, give each check a
`Check | Result | Evidence` row with Pass, Fail or Blocked, the command or test and tool
version, or why it could not run. Keep unrun checks as Blocked, including every untested
assistive technology. A historical run CI does not repeat stays Blocked with its date;
never present it as a current Pass.

## Reporting a barrier

[Open an issue](https://github.com/ikigai-rs/ikigai-ledger/issues/new?labels=accessibility) with
the `accessibility` label (the link sets it when GitHub lets you add labels; otherwise a
maintainer adds it): what you were doing, what happened, and the host, terminal and any assistive
technology you used, if you are comfortable sharing them. Anything security-sensitive goes through
[private vulnerability reporting](https://github.com/ikigai-rs/ikigai-ledger/security/advisories/new).
**We acknowledge a report within 7 days**, and promise nothing further.

## Change history

Historical implementation notes below describe their dated changes, not current accessibility
verification. The table above records current checks and their limits. No historical
accessibility run is promoted to Pass.

| Date | Change |
|---|---|
| 2027-01-01 | Resume separates checked facts from attributed data. The claim points to it and the revision filters name invalid arguments. See the Resume checks for ledger #5457. |
| 2026-11-15 | Ledger #3625 expands item-line priorities, uses real plurals in empty `next`, labels comment stamps and names each doctor remedy's check and item. Updated `tests/faces.rs` golden strings deliberately after auditing gonk, starter and watch consumers; JSON, Turtle and machine-read write answers stay stable. New regression tests failed before the fix and pass afterward. No assistive technology was used. |
| 2026-12-09 | Ready conditions (ledger #4826) add the ready exclusion and cycle refusal to `next`, an inventory count, and ready detail, declaration, removal and doctor wording. `tests/ready_condition.rs`, `tests/ledgers.rs` and `tests/audit_minors.rs` exercise these faces. `tests/faces.rs` stays unchanged. Browser and assistive technology checks remain Blocked. |
| 2026-11-12 | Converted the evaluation record to explicit Pass, Fail and Blocked results, reran the named Rust tests on main, and recorded source-review limits and unrun assistive technology checks. |
| 2026-11-11 | Lifecycle loading refuses multiple values or a nonliteral value for a state's name, order, flight flag or drain. Each refusal names the state and field and says to keep or give it one literal value. The unit tests in `src/lifecycle.rs` reproduce the previously accepted documents and pin both new refusal sentences. A recoverable delete racing a cross-ledger link now gives the existing link refusal; `tests/cross_ledger_links.rs` forces the race for blocks and parent links. Existing plain faces are covered by `tests/faces.rs`; no browser, automated accessibility checker or assistive technology was used. |
| 2026-11-14 | Dispatch notes (ledger #3718) add a write answer, a read face, a renewal suffix and refusals, each saying in words the kind of comment, its recipient, its epoch and its grant; no sign alone marks a note. `tests/dispatch_note_gap.rs` pins the text. Existing plain faces are unchanged except that a renewal with unread notes gains its suffix. An acknowledgment (`acks=`) is the holder's; anyone else's is refused in one sentence naming the holder and its principal, saying that acknowledgments are the holder's and that nothing was written. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-16 | `omit=` and `comments=` on `items` and `next` (ledger #3781) shape the JSON face only; every JSON item gains the `omitted` field. No plain face changed: `tests/faces.rs` passes with only `omitted` added to its JSON literals. New refusals, one sentence each, name the argument and say in words what it accepts (`omit` names body, comments, attribution; `comments` names all, last, none), that `omit=comments` and `comments=last` contradict, or that a shape applies to the JSON face only and nothing was read. `tests/listing_shape.rs` checks them. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-17 | Text search over bodies and comments (ledger #3803): `match=`, `search=`, `search_mode=` and `whole_word=` on `items`, `count` and `next`. The plain `items` face gains, only under a search of bodies or comments, a line per matching field that names the item and says in words where it matched (`#1 matched in the body:`, `#2 matched in a comment:`), so the line is not tied to its item by indentation alone; the excerpt folds every run of whitespace, newlines included, to one space, so a comment's words cannot make a line of their own. No existing plain face changed: `tests/faces.rs` passes unchanged, and `tests/text_search.rs` pins the new lines and that a read naming none of the new inputs is byte-identical on every face. New refusals, one sentence each, name the argument and what it accepts (`match` names title, body, comments; `search_mode` names all, any; `whole_word` says `true` or `false`). No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-24 | Commit order (ledger #4199): an item's comments in its detail and its history are listed in the order the store committed them, by `ledger:itemRevision`, not by their stamps. No plain face gains or loses text: the lines are the same and only their order can differ, on an item written from hosts whose clocks disagree; a comment's stamp still shows the time its host's clock gave. The JSON face says `"order": "approximate"` on a record written before revisions. `tests/faces.rs` passes unchanged; `tests/skew_research.rs` pins the order. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-26 | The fair claim queue (ledger #4455) adds the `wait:item:{id}` face, a join's and a leave's answers, the `offers` sweep's answer, the `next` reason `offered to … until …`, and refusals, each one sentence that names the item, the waiter (and its principal), when the offer or the place ends, and what to do. Whether a waiter is offered is said in a word. No existing plain face changed: `tests/faces.rs` passes unchanged; `tests/claim_queue.rs` pins the new sentences. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-26 | The fair claim queue's rework (hub review of PR 157): no new sentence shape. The offer refusal and `next`'s `offered to … until …` now name the same waiter and end for an offer that ended (the one it passed to); an offer to a lapsed place is no longer named at all. A dispatcher's claim that passes an offer answers as any claim does. `tests/claim_queue.rs` pins both sentences against each other; `tests/faces.rs` passes unchanged. No browser, automated accessibility checker or assistive technology was used. |
| 2026-12-09 | A declared close condition (ledger #4825) adds the condition's plain face, one detail line on an item that carries one, the declare, remove, acknowledge, withdraw and override answers, the close refusal, the declaration refusals and three doctor checks, each in words as listed above; every status is a word and no sign stands alone. Every other face is unchanged: `tests/faces.rs` passes unchanged, and the doctor names the new checks only on a ledger that holds a condition. The new text is pinned in `tests/close_condition.rs` and `tests/close_condition_gap.rs`. The first review of PR 175 added the copy-bound refusal, a met resource's `use:ready` sentence of its own (it no longer speaks of `when=close` and writing, which an Exists does neither of), and exact pins for every refusal, both faces and each declaration (`tests/close_condition_at_scale.rs`). The second review added the query-bound sentences: the detail line and the refusals of an item with more parties than one check holds, in the ledger's words, and exact pins for six more declaration refusals (`tests/close_condition_query_bound.rs`, `tests/close_condition.rs`). No assistive technology was run. |
| 2026-12-09 | The close condition says waiting or stuck as things stand (ledger #4830). The plain face says which and labels the reason in words. The doctor names the first reason and tells the reader how to act. The inventory says the number with a singular or plural noun. Condition refusals and the existing `next` output are unchanged. Automated text checks and manual source review only. No assistive technology was run. |
| 2026-12-27 | When an item closed (ledger #5285): the detail of a closed item gains one labeled line, `closed:   2026-09-15T00:00:00.000Z`, after `updated:`, marked `(claimed)` in words when an importer dated it, as `filed:` is. An open item, and a closed one with no stored date, show no such line, so their detail is unchanged; the item line, listings, `next`, write answers, the doctor and refusals are unchanged. The JSON item gains `closed_at` and, for an imported date, `closed_at_source`. `tests/closed_at.rs` and `tests/attribution_events.rs` pin the line; `tests/faces.rs` passes with only `closed_at` added to its JSON literals. No browser, automated accessibility checker or assistive technology was used. |
| 2026-10-31 | First version. |
| 2026-11-01 | `close closed-at=` (ledger #2819) adds refusals; each names the argument, the reason and the remedy in words. No plain face changed: `tests/faces.rs` passes unchanged. |
| 2026-11-01 | Aliases (ledger #2828) add write answers (`scheme gh owned by …`, `gh:acme/web#12 names acme#12 …`, `… no longer names …`) and refusals, each naming in words the alias, the scheme, its owner or the item that already holds it, and the grant that would do. An alias value appears percent-encoded in an IRI (`acme%2Fweb%2312`), which may be cumbersome when read aloud; the decoded value is what every answer shows. No existing plain face changed: `tests/faces.rs` passes unchanged. |
| 2026-11-01 | Links across ledgers (ledger #2829) add one detail line, `blocked-by: <IRI> (open; in the ledger cli, not readable under your grants)`, a `child:` line of the same shape, the `next` reason `blocked by <IRI> in the ledger cli`, a `⚠ not mirrored:` line a close or reopen adds when a target was beyond its grants, and refusals naming the grant (`urn:cap:ledger:link-in:acme`, the target graph's store grants) and the remedy. The status and whether the reader may read the other ledger are said in words. The blocker is named by its full IRI, which may be cumbersome when read aloud; its number is in the other ledger and is not this ledger's to show. No existing plain face changed: `tests/faces.rs` passes unchanged. |
| 2026-11-01 | An importer's history (ledger #2843) adds a write answer that says in words what was recorded, what was recorded already and that the item did not change, and it avoids a parenthesized plural; a history line for an imported event, marked in words; and refusals, each naming the event, the term or date and what is accepted, and saying nothing was written. Anyone else is told to write the change itself. A value that would break a history's one line per event is refused. The line for an event no importer wrote is unchanged, and so are the other plain faces: `tests/faces.rs` passes unchanged. `tests/imported_history.rs` pins the new line byte for byte; no assistive technology was used. |
| 2026-11-02 | A lifecycle's legal moves (ledger #2863) add a `Conflict` refusal that names in words the lifecycle, the pair, every legal move from `from` (or that there is none) and that nothing was written; refusals at load, one sentence each; and, only for a lifecycle that declares moves, `moves to: …` at the end of each state's line on the plain lifecycle face. A lifecycle with no moves, the built-in included, reads as it did, and the other plain faces did not change: `tests/faces.rs` passes unchanged. `tests/lifecycle_moves.rs` pins the new text byte for byte; no assistive technology was used. |
| 2026-11-02 | A state event's lifecycle version (ledger #2864) adds words to a state change's history line, `lifecycle version 2` or `no lifecycle version recorded (written before 0.18.0)`, before who did it, so that line reads longer; refusals at load, one sentence each, that name the lifecycle and what to add or fix. Other history lines and the other plain faces did not change: `tests/faces.rs` passes unchanged. `tests/lifecycle_version.rs` pins the new text byte for byte; no assistive technology was used. |
| 2026-11-02 | `next drain=` and `next state=` (ledger #2865) add a refusal for each, one sentence that names the value, the lifecycle, every drain or state it accepts and the lifecycle's IRI. A filtered `next` reads as `next` does, with fewer items on it, and a filter that admits nothing says the existing `nothing is ready` sentence. No plain face changed: `tests/faces.rs` passes unchanged. `tests/next_state_filter.rs` pins the refusals byte for byte; no assistive technology was used. |
| 2026-11-06 | A listing across ledgers (ledger #3190) adds `ledgers=` to `items` and `count`. Existing row shapes, page footers and single-ledger faces remain unchanged. A malformed comma-separated name is refused with the `ledgers` argument named and the ledger naming rule in words. `tests/listing_union.rs` checks the union, omitted unreadable ledgers in all three faces, shared filters, global paging, ties, and comments and link numbers from each row's graph. `tests/faces.rs` pins the existing plain and JSON output unchanged. This repository emits text and has no page, themes or browser accessibility checks; the gonk page's integration and checks in all themes belong to its follow-on. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-06 | Priority filters (ledger #3203) add `priority` and `without_priority` to `items` and `count`, including unions. Refusals name the argument and say in words which values are accepted, including `none (no priority set)`; empty comma entries are refused by the same sentence. Existing faces are unchanged. `tests/priority_filter.rs` checks the new refusal sentences and filter/count parity; `tests/faces.rs` pins existing output. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-06 | Listing sort (ledger #3192) adds `sort` to `items`. Rows and footers keep their shape. Unknown keys and landing cycles are refused in words with accepted keys or a remedy. `tests/listing_sort.rs` checks every key and direction, ties, paging, cycles, cross-ledger links and capability isolation; `tests/faces.rs` pins existing faces. This text-only library has no page, themes or browser accessibility checks; gonk's follow-on owns those checks in all themes. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-06 | Dated closes and reopens (ledger #2943) now mark their history time with `(claimed)`, matching other events with source dates; JSON history also includes their commit time. `tests/dated_replay.rs` checks both status events in plain text and JSON and keeps undated status output unchanged. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-06 | A label with a space (ledger #2634) is refused wherever it would be added, by the label endpoint (argument `content`) or by `append labels=` (argument `labels`, refusing the whole append): one sentence that names the label, the first character outside the grammar in words (`a space`, `a tab`, `a line break`, or the character itself), what a label may hold, and to add each word as its own label. No existing face changes. `tests/audit_minors.rs` checks the refusal on both paths for a space, a tab and `/`, that nothing is stored, and that an old label with a space can still be removed. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-07 | A close or a reopen in a ledger with many closed items (ledger #3256) lands where it used to be refused by the store's copy bound. It adds one `Conflict` refusal, given only when the item's status changed eight times while the close or reopen was being written: one sentence naming the item, saying in words that the write may not have been recorded, and that the remedy is to read the item and send the close or reopen again. No existing face changes: `tests/faces.rs` passes unchanged. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-13 | A ledger's sessions (ledger #3647) add a plain face: a first line naming the ledger, the order and the offset in words, or the sentence `acme has no recorded sessions`; the per-session block of an item's sessions, with an `item: acme#1 urn:…` line; and, when more follow, a closing sentence `more sessions follow: read again with offset=50`. It states no count, so it adds no parenthesized plural. The item is named by its short number and full IRI, the IRI cumbersome to hear as noted above. A refusal under the wrong grant names both grants that would do. No existing plain face changed: `tests/faces.rs` passes unchanged. `tests/session_set.rs` checks the first line, the item line, the closing sentence and the empty sentence; no browser, automated accessibility checker or assistive technology was used. |
| 2026-11-13 | The ledger inventory (ledger #3654) adds a JSON face with a schema version and each readable ledger's name, graph IRI, open count and total. It uses the same rows, order and grant checks as the existing plain and Turtle faces. No plain output or refusal wording changes. `tests/ledgers.rs` pins the JSON, capability filtering, empty results and missing-store-grant refusal; `tests/faces.rs` passes unchanged. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-13 | Session summaries in their own graph (ledger #3661) add the migration's plain answers on `sessions` (`plan`, `move`): sentences stating in words how many summaries, which graphs, and whether anything was written, and one indented line per summary in a plan. Counts are written as numbers with a singular or plural noun as the count needs (`1 session summary`), never a parenthesized plural. Graphs are named by full IRI, cumbersome to hear as noted above. Three refusals are added, each one sentence naming the missing store tokens, the session graph and why it needs them, and for a worker that a grant written before ledger #3661 lacks them: recording a summary, reading sessions, and deleting or purging without the session graph's grants. No existing plain face changed: `tests/faces.rs` passes unchanged. `tests/session_graph.rs` checks the plan, move and nothing-to-move answers and the worker refusal; no browser, automated accessibility checker or assistive technology was used. |

| 2026-11-14 | Removing a label the item does not hold (ledger #3672) now answers `NotFound` with the item and label in words (`#1 has no label worker:pool`), without changing the item or its history. Delete refuses `label=` as `InvalidArgument`, naming `label` and saying to pipe the label text or send it as `content`. Successful removal keeps its existing `unlabeled` sentence. `tests/label_edit.rs` pins these refusals, successful removal, and unchanged item and history on refusal; `tests/write_after_delete.rs` forces two removals to race and checks that only one succeeds and records an event. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-24 | A reused `key=` with different content (ledger #4058): a keyed append whose key is taken by an item filed with another title, body or labels answers `#12 <iri> existing open differs`, a fourth word after the status, and `"differs": true` in JSON. The fact is said in a word, not by a sign or a code; a caller reading three words reads the same `existing <status>` as before. A replay with the same content, and any key filed before this change, answers exactly as before. `tests/faces.rs` pins the unchanged JSON `existing` answer and the new one; `tests/keyed_differs.rs` pins the plain and JSON faces for a match, a mismatch in each field, closed, deleted and purged items, and keys without a fingerprint. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-24 | Request tokens (ledger #4059) add `idempotency-key=` to comment, note, decision, close, reopen, defer and a claim's release. A retry under a token answers the first answer byte for byte, so it reads exactly as the first did and adds no marker. Three refusals are added, each one sentence from ikigai-core naming the token: a malformed token says in words what is wrong and which characters it takes (`character 4 (' ') is not allowed in an idempotency key, which takes ASCII letters, digits and - . _ ~ :`), a token reused for another request says `` `retry-7f3a` was used for a different request ``, and a repeat while the first still runs says the request under that key is still in progress (RetryAfter). No existing plain face changed: `tests/faces.rs` passes unchanged. `tests/idempotency_key.rs` checks the replayed bytes and the refusals. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-24 | A state move (ledger #4061) takes `idempotency-key=` too. A retry under a token answers the first transition byte for byte (`#1 queued (was filed)`), so it reads exactly as the first did and adds no marker. No new refusal: a malformed token, a token reused for another request and a repeat while the first still runs give the three sentences added by ledger #4059, and a racer still gets the same Conflict sentence as before. No existing plain face changed: `tests/faces.rs` passes unchanged. `tests/idempotency_key.rs` checks the replayed bytes. No browser, automated accessibility checker or assistive technology was used. |
| 2026-11-25 | Append (ledger #4057) accepts `idempotency-key=` and replays the first filing receipt byte for byte, with no new marker. If the first answer was already `existing` because `key=` was taken, the retry repeats that exact answer too. It uses the same token refusals as other writes. `tests/idempotency_key.rs` checks the plain and JSON receipts and the refusals, and `tests/faces.rs` pins the unchanged write answers. No browser, automated accessibility checker or assistive technology was used. |
| 2026-12-30 | A page of one item's comments (ledger #5496): `comment` answers Source with a plain face whose first line says the count and the order in words and whose last line says whether older comments remain and how to read them; refusals name `before`, `limit` or `max-bytes` and say nothing was read. `item:{id}` takes `comments=` with the refusals it has on `items`. No existing plain face changed: `tests/faces.rs` passes unchanged. `tests/comment_page.rs` pins the new lines. No browser, automated accessibility checker or assistive technology was used. |
