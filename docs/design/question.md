# Design: an agent asks a person a question and keeps its claim

Status: **design** (ledger #5246), for Brian to decide. No code changes. The build items at the
end follow his decisions. The idea comes from the Linear research (ledger #5243, ikigai-gonk PR
520, `docs/research/linear-2026-12.md`). Linear records a question as its own activity
(`elicitation`), shows the session as `awaitingInput`, and sends the reply back to the same
session. Ledger #5257 (one page for everything waiting on a decision) is being designed at the
same time and will show these questions.

## Resource map

Names are singular and type first. Every partition is by a named key.

| Name | Holds state or composed | How |
|---|---|---|
| `ledger:awaiting <urn:iki:ledger:awaiting:person>` on the item | **state** | One more value of a property that exists (`src/vocabulary.ttl:697`). It is written in the same update as the question and cleared in the same update as the answer, close, reopen, hand-back, release or takeover. |
| `ledger:question true`, `ledger:questionEpoch`, `ledger:questionHolder` on a comment | **state** | Written on the question comment by the ledger itself, never from the caller's text, the same way `ledger:handBack` and `ledger:handedBackBy` are written on a hand-back. |
| `ledger:questionChoice` on a question (build item 6) | **state** | An ordered list of short answers the person can pick from. Reserved now and not written until step 6. |
| `ledger:answers` on a dispatch note | **state** | Links the note to the question it answers. Written in the same update that clears `ledger:awaiting`. |
| `urn:iki:ledger:{ledger}:comment item= epoch= asks=true` | **write** (Sink, exists) | Gains `asks=true`. Writes the question and the state in one update, as `handback=true` does. Fenced by the claim epoch and limited per claim. |
| `urn:iki:ledger:{ledger}:note item= epoch= answers=<question>` | **write** (Sink, exists) | Gains `answers=`. Writes the answer as a dispatch note to the holder and clears the state in one update. |
| `urn:iki:ledger:{ledger}:transition` entries `asked` and `answered` | **state** | Two more kinds in the transition feed. Each is written in the same update as the change it records. This is how a person gets told. |
| `urn:iki:ledger:{ledger}:items awaiting=person` | **composed** | A listing filter on the existing property. `awaiting=dispatcher` comes free with it. |
| `urn:iki:ledger:{ledger}:next`, excluded `why: awaiting-person` | **composed** | A new reason computed from the state. Today every `awaiting` value is reported as `awaiting-dispatcher` (`src/select.rs:624`). |
| doctor check `question-stale` | **composed** | A question older than a threshold the caller gives, the way `awaiting-stale` works. |
| gonk named view `question` | **composed** | `items awaiting=person` across the ledgers gonk serves, oldest first. It lives in gonk. |

## The claims in the item, checked

These were read at `965d5d2` (ikigai-ledger 0.28.1). gonk-starter was read through the GitHub
API at its default branch, not checked out.

| Claim | Holds? | Where |
|---|---|---|
| The ledger has one waiting state, `awaiting: dispatcher`, set by `comment handback=true` | **Yes** | `src/vocabulary.rs:40`, `src/endpoints.rs:1648` |
| Handing back loses the claim | **Yes, in the worker loop.** The ledger's `handback=true` does not release anything, but the loop releases right after it. | gonk-starter `docs/dispatch-lifecycle.md`, "Hand back: keyed evidence comment; … release `from=` holder" |
| Dispatch notes run only from the dispatcher to the holder | **Yes.** `note` needs `close:` or `write:`, a principal and the current epoch. | `docs/dispatch-notes.md`, `src/endpoints/note.rs` |
| Workers treat ordinary comments as data | **Yes** | `docs/dispatch-notes.md`, "The gap" |
| `next` does not offer an awaiting item | **Yes, for any value.** It still names every value `awaiting-dispatcher`. | `src/select.rs:624` |
| A person cannot tell "working" from "stuck" | **Yes.** Nothing records a question. | |

Four more facts this design depends on were reproduced with a throwaway test. It was run on
`965d5d2`, with `cargo test --test zz_question_repro -- --nocapture`, and was not committed. The
test writes `ledger:awaiting <urn:iki:ledger:awaiting:person>` straight into the store, which is
what an older host would read once a newer host had written a question:

```text
awaiting json: "urn:iki:ledger:awaiting:person"
line: acme#1  open    no priority set  Fix the widget  awaiting-urn:iki:ledger:awaiting:person
next plain: nothing is ready (1 open item excluded: acme#1 handed back, awaiting the dispatcher)
dispatcher ordinary comment: "… cleared-awaiting"   after: awaiting null
worker handback=true:        "… awaiting-dispatcher" after: awaiting "dispatcher"
worker ordinary comment:     after: awaiting "urn:iki:ledger:awaiting:person"
```

So today:

- an unknown value is shown as a raw IRI;
- `next` describes it in the wrong words;
- **any comment from a dispatcher clears it** (`src/endpoints.rs:5379`), even a remark that answers nothing;
- a hand-back replaces it.

Decisions 3 and 4 and the upgrade section depend on these facts.

## The flow, in one paragraph

The agent decides that a person must decide something. It tells its worker loop. The loop
sends `comment item=12 epoch=3 asks=true` with the question as content. In one update, the ledger
writes the comment as a question (holder, epoch), sets `ledger:awaiting` to `person` and appends an
`asked` transition entry. The claim and its epoch stay the same. The loop ends the agent's run,
remembers its session, and frees its slot for other work. gonk sees the `asked` entry and tells
a person. A person who holds `close:` or `write:` answers with
`note item=12 epoch=3 answers=<question>`. In one update, that writes a dispatch note to the
holder, links it to the question, clears `awaiting` and appends an `answered` entry. The loop
sees the note (through the note count in its renew answer, or the transition feed), renews the
lease at epoch 3, and resumes the agent with the answer marked as the dispatcher's.

## Answers to the item's questions, and the decisions for Brian

Each section ends with a **Decision** and a recommendation.

### 1. What the agent does while it waits

| Option | For | Against |
|---|---|---|
| **Keep the process alive** and block on the answer | Simplest for the agent. Its context is intact. | Holds a worker slot, a machine and a wall-clock budget for hours or days. The worker loop's run limit (45 minutes for this worker) ends it anyway. A crash loses the wait. |
| **End the run, resume with the answer** | Frees the slot and the budget. The wait can last days. Resuming the same harness session keeps the context. If the session is gone, the item, its comments and the answer are enough to start fresh. | The loop must remember the session id per parked claim, and a resumed agent must see that time has passed (main may have moved). |
| **Move on to other work in the same run** | Uses the time. | One agent then holds two items' contexts. Its claim on the first sits beside work on the second. The answer arrives at a point where the agent has to switch back. This is the guessing problem again, just later. |

**Decision 1: end the run and resume with the answer.** Recommended. The loop records the
harness session id it already sends in `ledger:sessionId` summaries. On resume it tries that
session first. If the session is gone, it starts fresh with the item and the answer. Either way
it first runs `git fetch` and tells the agent how long the wait was.

### 2. The lease during a long wait

A lease is "work in flight" (`src/claim.rs`). While a person is deciding, nothing is in flight,
and an expired lease must not make a question look like a stalled claim.

What already holds: `next` checks `awaiting` before the lease (`src/select.rs:619`). The stalled
view and the lapse sweep skip any awaiting item (`src/endpoints/lapse.rs:107`), and so does the
doctor's `abandoned` check. Only the doctor's `lease-expired` check
(`src/doctor/lease_expired.rq`) still reports it.

**Decision 2: leave the lease as it is, and treat an item awaiting a person as not stalled.**
Recommended.

- The question write does not touch `ledger:leaseExpires`. The loop stops renewing while the
  item is parked.
- The doctor's `lease-expired` check skips items awaiting a person, as `abandoned` and the
  lapse sweep already do. The new `question-stale` check takes over and reports a question
  older than the threshold the caller gives (gonk suggests 2 days). It is reported by the
  question's age, not the lease's.
- On resume the loop renews first, with `claim renew=true epoch=<n>`. A renewal needs
  `Guard::Mine` (held by this holder), not a live lease, so it works after any wait. Build
  item 1 adds a test for this.
- Rejected: a lease that pauses itself, or a much longer "question lease". Either one adds a
  second clock to every lease reader, and these readers already have the rule they need: an
  awaiting item is not stalled.
- **After the answer: one claim period to resume** (decided by Brian on 2026-12-27, ledger
  #5301). Once the answer to the last waiting question clears the wait, the holder has one full
  claim period to resume: the claim's own lease length (`ledger:lease`), counted from the time
  of that answer (the note that `ledger:answers` a question of the item asked at the claim's
  current epoch, never `ledger:awaitingAt`, which other comments also write). The claim counts
  as run out at the later of that and `ledger:leaseExpires`. Until then the item is not stalled;
  after it, it is stalled as any claim is. Nothing is stored and no lease is extended: the rule
  is `model::answer_grace`, read by `next`, the stalled view, the lapse sweep and the doctor's
  `lease-expired`, so the four agree. A withdrawn question, a wait that ended with no answer
  and a claim with no lease give no grace. Before this, an item answered after its lease ran out
  was stalled the moment it was answered, before its holder could renew.

### 3. Who may answer, and an answerer who did not dispatch

**Decision 3a: anyone holding `close:{ledger}` or `write:{ledger}` with a principal may answer.**
Recommended. This is the grant `note` already requires and the one this ledger treats as the
dispatcher (`is_dispatcher`, `src/endpoints.rs:1613`). The answer has to be a note, because a
worker treats every ordinary comment as data, and the note records who answered and under
which grant. If the person who answers is not the one who dispatched, the answer is still
accepted. The note records the answerer's verified principal and grant, and every face shows
"answered by …". The worker loop trusts it as it trusts any dispatch note: it may stop,
redirect or narrow the work, and it never widens the worker's grant
(`docs/dispatch-notes.md`, "What a note can never do"). A dedicated grant ("may instruct
workers but not close") stays open, as the dispatch-notes design left it.

**Decision 3b: an ordinary comment from a dispatcher does NOT clear a question.** Recommended,
and it is a change. Today any dispatcher comment clears any `awaiting` value (reproduced above).
For a hand-back that is right, because the dispatcher's words are the answer. For a question it
is a trap. A remark like "looking at this tomorrow" would end the wait, and the agent would
never hear it, because ordinary comments are data. The clearing rule becomes: a dispatcher
comment clears `awaiting dispatcher` and leaves `awaiting person` alone. The comment's answer
says so: `commented on #12 (…); the question is still waiting: answer it with note answers=…`.

**Decision 3c: the first answer wins, and a second one is refused.** Recommended. The answer's
update holds only while the question is unanswered and the claim is still at its epoch. A second
answer gets `Conflict: #12's question was already answered by <principal> at <time>; send a
note without answers= to add to it`. Nothing is written.

### 4. A question and a hand-back at once

`ledger:awaiting` has one value. Keeping it that way keeps `next` and every reader simple.

**Decision 4: no, an item holds one or the other.** Recommended.

- **Asking while handed back is refused**: `Conflict: #12 is handed back, awaiting the
  dispatcher; a question needs a claim that is still working`. A hand-back is the end of a
  claim's work, and in practice the claim is released.
- **Handing back while a question waits is allowed**, and the hand-back replaces the
  question, as it does today. The question is then shown as `withdrawn by the hand-back at …`,
  and a later `answers=` to it is refused. A worker that gives up waiting can still hand back.

What clears each value:

| Event | Clears `awaiting dispatcher` | Clears `awaiting person` |
|---|---|---|
| `note answers=<question>` | (not applicable) | **yes**, records `answered` |
| An ordinary comment from a dispatcher | yes (today) | **no** (decision 3b) |
| `comment rejects=true` | yes (today) | no. The holder withdraws a question by handing back or releasing |
| `handback=true` | (sets it) | **yes**, replaced (today's behavior, kept) |
| Release by the holder, or a dispatcher's release | no (today) | **yes**. There is no claim left to answer |
| Takeover | no (today) | **yes**. The question was for the old epoch |
| Close, reopen | yes (today) | yes |

Releasing clears a question because the answer is a note at the claim's epoch. Without that
claim, nothing could be addressed. The question is shown as `withdrawn: the claim was
released`.

### 5. Choices or text

**Decision 5: text only at first, with the vocabulary for choices reserved.** Recommended. A
text question and a text answer are enough to stop guessing, and they need no new UI. Build
item 6 adds `asks=true choice=<text> choice=<text> …` (at most 5, each at most 80 characters),
stored as `ledger:questionChoice` in order, and `note answers=<q> choice=<n>`. The note's text
then defaults to the chosen words, so the record reads the same with or without the UI. gonk's
view and #5257's page can then offer one button per choice. Doing it later costs no migration,
because a question without choices stays valid.

### 6. What stops an agent asking instead of working

The ledger cannot judge whether a question was needed. It can make asking cost something,
limit how often, and make every question visible.

**Decision 6: a limit per claim epoch, checked inside the write.** Recommended: **two
questions per claim epoch** by default, with the host able to change the limit through a new
`SpaceConfig` setting. The ask update counts the questions already at that epoch in its own
`WHERE`, so two asks racing cannot both pass. A third ask gets `Conflict: #12 has already asked
2 questions at epoch 3, the most a claim may ask; hand the item back instead`. Beside it:

- Only the holder at the current epoch may ask: `epoch=` is required and checked by the
  fencing clause claims already use. So a commenter who is not the holder cannot park someone
  else's item.
- Every question is a comment. It stays in the item's history and in the session summary
  count (`questions` beside `turns`), so a dispatcher can see which agents ask a lot.
- The loop's rules for the agent say when asking is right: a decision that is a person's to
  make (scope, risk, a contradiction in the brief), not a fact the agent could look up.

### 7. The worker loop (`ikigai-gonk-starter`), and an older worker

The changes, all in the loop:

1. **An ask tool for the agent.** The agent does not write to the ledger. The loop gives it a
   command (for example, writing `<item>.question` the way it writes `<item>.report`). After
   the agent exits, the loop posts `comment asks=true epoch=<n>`.
2. **Park instead of hand back.** If the ask was accepted, the loop does not release the claim.
   It records `(item, epoch, session id, question IRI)` in its state and stops renewing. If the
   ask was refused (for example, over the limit), it hands back as today, with the refusal
   quoted.
3. **Resume.** On each tick, the loop checks its parked claims for an answer: the
   `answered` transition entry, or `notes after=<question>`. When one arrives, it renews at the
   epoch and resumes the session, passing the answer as a dispatch note between the fixed rules
   and the task. The run gets a fresh wall-clock budget, and a cap per claim limits the total.
4. **Parked claims that ended.** A release, takeover, close or hand-back done by someone else
   withdraws the question. The loop drops its record and does not resume.
5. **Skip rules.** `worker-skips-awaiting-dispatcher` already makes the loop skip a handed-back
   item. An item awaiting a person is skipped the same way by any worker that is not its holder.

An **older worker** never asks, so it never parks its own claim. It cannot be offered an item
awaiting a person, because every `next`, old or new, excludes any `awaiting` value. If an older
worker holds a claim that a newer tool parks, it keeps renewing until its run ends and then
releases, which withdraws the question. That is safe, though the question is lost. Roll the loop
out before any agent is allowed to ask (see the upgrade section).

### 8. How a person learns a question is waiting

- **Pushed:** the `asked` transition entry is written in the same update as the question, so
  it can never be missed or come before the question. gonk's dispatcher tick already reads the
  feed and routes lapses to a person when the host asks for that. It routes `asked` the same
  way: to whoever dispatched the item, and to the ledger's people otherwise.
- **Pulled:** the gonk view `question`, ledger #5257's decision page, `items awaiting=person`,
  and `next`'s excluded list (`waiting on a person to answer a question from worker-1`).
- **Late:** the doctor's `question-stale` check.

**Decision 8: route `asked` through the dispatcher tick to the dispatcher first.** Recommended.
Whether the routing is a gonk notification, mail or #5257's page alone is for gonk to decide.

## Decisions for Brian, in one list

| # | Decision | Recommendation |
|---|---|---|
| 1 | What the agent does while it waits | End the run, keep the claim, resume the same session with the answer |
| 2 | The lease during a wait | Leave it as it is. An item awaiting a person is not stalled. Add the doctor check `question-stale`. Renew on resume. After the answer, one claim period to resume before it counts as stalled (ledger #5301) |
| 3a | Who may answer | Anyone with `close:` or `write:` and a principal, through `note answers=`. The answerer is recorded and shown |
| 3b | An ordinary dispatcher comment on a question | Does not clear it (a change from today's rule for any `awaiting` value) |
| 3c | Two answers | The first wins. The second is a Conflict and writes nothing |
| 4 | A question and a hand-back at once | Never both. Asking while handed back is refused. A hand-back replaces a question |
| 5 | Choices | Text first. Choices are build item 6, and their vocabulary is reserved now |
| 6 | Asking instead of working | 2 questions per claim epoch, enforced in the write and configurable by the host |
| 7 | Worker loop | Ask tool, park, resume, drop when withdrawn. Roll the loop out before agents may ask |
| 8 | Telling a person | An `asked` transition entry, routed by gonk's dispatcher tick. A gonk view and #5257's page |

## Upgrade from older versions

- **Stored data:** nothing to migrate. No store holds `awaiting person` until a new host
  writes a question. The new terms are added to the vocabulary, so redeploy `/ns/ledger` when
  releasing.
- **An older ledger host reading a store a newer host wrote** (reproduced above):
  - It shows the value as a raw IRI: `awaiting-urn:iki:ledger:awaiting:person`.
  - `next` still excludes the item, but says `handed back, awaiting the dispatcher`.
  - **Any dispatcher comment clears the question**, and the agent never hears that. Its claim
    then sits parked with nothing to wake it until `question-stale` or the lease report flags
    it.
  - So **upgrade every host serving the ledger before any worker asks**, as 0.28.0 asked for
    guarded writes.
- **A worker loop on an older host:** an older `comment` does not declare `asks`. It either
  refuses the argument or writes an ordinary comment and sets nothing. In the second case, a
  loop that parked would wait forever. So the loop must check the comment action's `Meta` for
  `asks` before allowing an agent to ask, and if it is missing, it must hand back as today.
  Likewise for `answers` on `note`.
- **Older JSON clients:** `item.awaiting` gains the value `"person"`, `next` gains
  `why: "awaiting-person"`, the transition feed gains `asked` and `answered`, and a comment
  entry gains `"kind": "question"` with `"epoch"`, `"holder"` and `"state"`
  (`waiting`, `answered`, `withdrawn`). A client that treats any non-null `awaiting` as "not
  for a worker" is unaffected. One that compares `why` with `awaiting-dispatcher` exactly will
  treat the new reason as unknown, so it should handle unknown reasons.
- **Older Turtle readers:** they see a comment with extra triples, and an `awaiting` IRI they do
  not have a label for.
- **Older worker loops:** see question 7. They never ask and are never offered an item
  awaiting a person.

## Accessibility

Following `ACCESSIBILITY.md`: the state is always said in words, never by a sign, a color or a
position alone. Times are ISO 8601. Who asked and who answered are named. Every refusal says what
was refused, why, and what to do instead. Proposed text (exact wording to be pinned by the build
items' tests):

```text
#12  open    priority 1  Fix the widget  claimed:worker-1  awaiting-person

  awaiting: a person, to answer a question from worker-1 (asked 2026-12-24T10:00:00.000Z)

  comment by urn:iki:gonk:client:ab12 (verified) at 2026-12-24T10:00:00.000Z:
    question from worker-1 at epoch 3, waiting for an answer
    Should the migration keep the old column for one release, or drop it now?

  comment by urn:iki:gonk:passkey:dddd (verified) at 2026-12-24T15:20:00.000Z:
    note to worker-1 at epoch 3, sent under the dispatcher grant
    answers the question from worker-1 asked at 2026-12-24T10:00:00.000Z
    Keep it for one release.
```

- `next`: `not #12: waiting on a person to answer a question from worker-1`.
- Question states in words: `waiting for an answer`, `answered by <principal> at <time>`,
  `withdrawn by the hand-back at <time>`, `withdrawn: the claim was released`.
- Choices (build item 6) are a numbered list, one per line (`choice 1: keep the column`), so a
  screen reader announces each choice and an answer can name its number.
- The refusals are written out in decisions 3c, 4 and 6. Each names the item, the epoch or
  principal involved, and the way forward.
- The gonk view and #5257's page are HTML. They are gonk's to make accessible (WCAG 2.2 AA),
  including one labeled button per choice, and gonk's build item tests them.

## Draft build items, in order

Each item covers one repository and comes with its acceptance test.

1. **ikigai-ledger: ask a question.** Vocabulary (`urn:iki:ledger:awaiting:person`,
   `ledger:question`, `ledger:questionEpoch`, `ledger:questionHolder`, reserved
   `ledger:questionChoice`), `comment asks=true epoch=`, the per-epoch limit, the plain, JSON and
   Turtle faces, and the new clearing rules (decisions 3b and 4: release, takeover and hand-back
   clear a question, an ordinary dispatcher comment does not).
   *Acceptance test* `tests/question.rs::a_holder_asks_and_keeps_its_claim`: the holder at
   epoch 3 asks. The item then shows `awaiting-person` and is still claimed at epoch 3, and the
   comment is a question. A dispatcher's ordinary comment leaves it waiting. A third ask at
   epoch 3 is a Conflict and writes nothing. A non-holder's ask is refused. A renewal at epoch 3
   after the lease has expired succeeds.
2. **ikigai-ledger: answer a question.** `note answers=<question>`, the clearing write, the
   first-answer-wins Conflict, and the `asked` and `answered` transition entries.
   *Acceptance test* `tests/question.rs::the_first_answer_clears_and_reaches_the_holder`: a
   dispatcher's answer clears `awaiting`. The note is addressed to the holder at epoch 3 and
   carries `ledger:answers`. A second answer is a Conflict. The feed holds `asked` and then
   `answered`, and each was written in the same update as its change.
3. **ikigai-ledger: reading questions.** `items awaiting=person|dispatcher`,
   `next`'s `why: awaiting-person` with its words, `lease-expired` skipping items awaiting a
   person, and the doctor check `question-stale`.
   *Acceptance test* `tests/question.rs::a_question_is_listed_not_stalled`: an item asked about
   with its lease expired appears in `items awaiting=person`, is excluded by `next` as
   `awaiting-person`, is absent from `stalled` and from the doctor's `lease-expired`, and
   appears in `question-stale` when asked with a threshold shorter than its age.
4. **ikigai-gonk-starter: park and resume.** The ask tool, the `Meta` check for `asks`,
   parking without release, resuming on an answer with a renewal first, and dropping a
   withdrawn question.
   *Acceptance test*: against a ledger fixture, an agent run that asks ends with the claim
   still held at its epoch and the slot free. An answer note resumes the same session with the
   answer marked as the dispatcher's. Against a host whose `comment` lacks `asks`, the loop
   hands back instead.
5. **ikigai-gonk: tell a person, and the view.** Route `asked` from the dispatcher tick, and add
   the named view `question` (oldest first, across ledgers) with a form to answer.
   *Acceptance test*: an `asked` entry produces exactly one notification to the dispatcher of
   record. The view lists the question with its asker and age, answering from it clears it,
   and an axe-core run of the view reports no violations.
6. **ikigai-ledger: choices.** `asks=true choice=…` and `note answers=<q> choice=<n>`.
   *Acceptance test* `tests/question.rs::a_choice_is_one_answer`: a question with three choices
   lists them in order on every face. `choice=2` answers with the second choice's words.
   `choice=4` is refused as InvalidArgument and writes nothing.

## Not decided here

- A dedicated grant for answering (or for notes in general), left open as in
  `docs/dispatch-notes.md`.
- Whether an answer may also widen or change the task. It may not, by the dispatch-note rules
  this design reuses. Changing the task is an edit to the item.
- Where exactly gonk routes the `asked` notification.
