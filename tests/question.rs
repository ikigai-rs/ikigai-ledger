//! **An agent asks a person a question and keeps its claim** (ledger #5261, step 1 of the
//! design in `docs/design/question.md`).
//!
//! - `comment asks=true epoch=<n>` writes the question and `ledger:awaiting
//!   <urn:iki:ledger:awaiting:person>` in one update; the claim and its epoch do not change;
//! - only the holder at the current epoch may ask, at most 2 times per epoch, counted in the
//!   update's own WHERE;
//! - asking while handed back is refused; a hand-back, release, takeover, close or reopen ends
//!   the question; a dispatcher's ordinary comment does not.

mod common;

use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use common::*;
use ikigai_core::{
    ArgRef, Capability, Endpoint, Error, Fallback, Invocation, Iri, Kernel, Representation,
    Request, Resolution, Scope, Space, Verb,
};
use ikigai_store::DurableStore;

const LEDGER: &str = "acme";
const A: &str = "urn:iki:gonk:client:aaaa";
const B: &str = "urn:iki:gonk:client:bbbb";
const D: &str = "urn:iki:gonk:passkey:dispatcher";
const LIVE: &str = "urn:iki:ledger:graph:acme";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

fn at(resource: &str) -> String {
    format!("urn:iki:ledger:{LEDGER}:{resource}")
}

fn grant(verbs: &[&str]) -> Capability {
    let mut scopes: Vec<String> = verbs
        .iter()
        .map(|verb| format!("urn:cap:ledger:{verb}:{LEDGER}"))
        .collect();
    scopes.push(graph_read(LEDGER));
    scopes.push(graph_write(LEDGER));
    Capability::scoped(scopes)
}

fn worker(principal: &str) -> Capability {
    grant(&["read", "claim", "comment"])
        .with_principal(principal)
        .unwrap()
}

fn dispatcher() -> Capability {
    grant(&["read", "claim", "comment", "close"])
        .with_principal(D)
        .unwrap()
}

fn with_item(kernel: Kernel) -> Kernel {
    sink(&kernel, &at("append"), &[("content", "Fix the widget")]);
    kernel
}

/// A ledger with one item, claimed by worker-1 (as A) at epoch 1 with a one-second lease.
fn claimed() -> Kernel {
    let kernel = with_item(kernel());
    claim(
        &kernel,
        &worker(A),
        &[("content", "worker-1"), ("lease", "1s")],
    )
    .unwrap();
    assert_eq!(epoch(&kernel), Some(1));
    kernel
}

fn claim(kernel: &Kernel, who: &Capability, args: &[(&str, &str)]) -> Result<String, Error> {
    let mut all = vec![("item", "1")];
    all.extend_from_slice(args);
    try_as(kernel, who, Verb::Sink, &at("claim"), &all)
}

fn comment(kernel: &Kernel, who: &Capability, args: &[(&str, &str)]) -> Result<String, Error> {
    let mut all = vec![("item", "1")];
    all.extend_from_slice(args);
    try_as(kernel, who, Verb::Sink, &at("comment"), &all)
}

fn ask(kernel: &Kernel, who: &Capability, epoch: &str, text: &str) -> Result<String, Error> {
    comment(
        kernel,
        who,
        &[("content", text), ("asks", "true"), ("epoch", epoch)],
    )
}

fn item_json(kernel: &Kernel) -> serde_json::Value {
    let view = source(kernel, &at("item:1"), &[("as", "application/json")]);
    serde_json::from_str(&view).expect("JSON")
}

fn awaiting(kernel: &Kernel) -> serde_json::Value {
    item_json(kernel)["item"]["awaiting"].clone()
}

fn epoch(kernel: &Kernel) -> Option<u64> {
    item_json(kernel)["item"]["claim"]["epoch"].as_u64()
}

fn holder(kernel: &Kernel) -> serde_json::Value {
    item_json(kernel)["item"]["claim"]["holder"].clone()
}

fn questions(kernel: &Kernel) -> Vec<serde_json::Value> {
    item_json(kernel)["item"]["comments"]
        .as_array()
        .expect("comments")
        .iter()
        .filter(|c| c["kind"] == "question")
        .cloned()
        .collect()
}

fn comment_count(kernel: &Kernel) -> usize {
    item_json(kernel)["item"]["comments"]
        .as_array()
        .expect("comments")
        .len()
}

fn conflict(result: Result<String, Error>, words: &str) -> String {
    match result {
        Err(Error::Conflict(message)) => {
            assert!(message.contains(words), "{message}");
            message
        }
        other => panic!("expected a Conflict saying {words:?}, got {other:?}"),
    }
}

/// ★ THE ACCEPTANCE TEST. The holder at epoch 1 asks: the item awaits a person and is still
/// claimed by the same holder at the same epoch, and the comment is a question on every face.
#[test]
fn a_holder_asks_and_keeps_its_claim() {
    let kernel = claimed();
    let answer = ask(
        &kernel,
        &worker(A),
        "1",
        "Keep the old column for one release?",
    )
    .unwrap();
    assert!(
        answer.starts_with("asked a question on acme#1 ("),
        "{answer}"
    );
    assert!(answer.trim_end().ends_with(" awaiting-person"), "{answer}");
    assert_eq!(awaiting(&kernel), "person");
    assert_eq!(holder(&kernel), "worker-1");
    assert_eq!(epoch(&kernel), Some(1));
    let asked = questions(&kernel);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["epoch"], 1);
    assert_eq!(asked[0]["holder"], "worker-1");
    assert_eq!(asked[0]["state"], "waiting");
    // The plain face says it in words.
    let plain = source(&kernel, &at("item:1"), &[]);
    assert!(plain.contains("  awaiting: person\n"), "{plain}");
    assert!(
        plain.contains("question from worker-1 at epoch 1, waiting for an answer"),
        "{plain}"
    );
    let line = source(&kernel, &at("items"), &[]);
    assert!(line.contains("awaiting-person"), "{line}");
    // The Turtle face carries the terms the ledger wrote.
    let turtle = source(&kernel, &at("item:1"), &[("as", "text/turtle")]);
    for term in ["questionEpoch", "questionHolder", "awaiting:person"] {
        assert!(turtle.contains(term), "{term} missing: {turtle}");
    }
    // `next` does not offer it.
    let next = source(&kernel, &at("next"), &[("as", "application/json")]);
    let next: serde_json::Value = serde_json::from_str(&next).unwrap();
    assert!(next["ranking"].as_array().unwrap().is_empty(), "{next}");
}

/// The JSON answer to the ask carries the question.
#[test]
fn the_ask_answer_in_json_is_a_waiting_question() {
    let kernel = claimed();
    let answer = comment(
        &kernel,
        &worker(A),
        &[
            ("content", "Which?"),
            ("asks", "true"),
            ("epoch", "1"),
            ("as", "application/json"),
        ],
    )
    .unwrap();
    let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(answer["comment"]["kind"], "question");
    assert_eq!(answer["comment"]["state"], "waiting");
    assert_eq!(answer["comment"]["epoch"], 1);
}

/// A third question at one epoch is a Conflict that writes nothing.
#[test]
fn a_third_question_at_one_epoch_is_refused() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "First?").unwrap();
    ask(&kernel, &worker(A), "1", "Second?").unwrap();
    let before = comment_count(&kernel);
    let said = conflict(ask(&kernel, &worker(A), "1", "Third?"), "has already asked");
    assert_eq!(
        said,
        "acme#1 has already asked 2 questions at epoch 1, the most a claim may ask (2); hand \
         the item back instead, so nothing was written"
    );
    assert_eq!(comment_count(&kernel), before);
}

/// ★ The limit is counted in the write, not only before it: asks racing from many threads
/// land at most twice.
#[test]
fn racing_asks_cannot_both_pass_the_limit() {
    let kernel = Arc::new(claimed());
    let handles: Vec<_> = (0..8)
        .map(|n| {
            let kernel = Arc::clone(&kernel);
            std::thread::spawn(move || {
                ask(&kernel, &worker(A), "1", &format!("Question {n}?")).is_ok()
            })
        })
        .collect();
    let landed = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|ok| *ok)
        .count();
    assert_eq!(landed, 2);
    assert_eq!(questions(&kernel).len(), 2);
}

/// The host sets the limit through `SpaceConfig`.
#[test]
fn the_host_sets_the_limit() {
    let store = DurableStore::in_memory().unwrap();
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            ikigai_ledger::SpaceConfig::default().questions_per_epoch(1),
        )) as Arc<dyn Space>,
    ]);
    let kernel = with_item(
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default())),
    );
    claim(&kernel, &worker(A), &[("content", "worker-1")]).unwrap();
    ask(&kernel, &worker(A), "1", "First?").unwrap();
    conflict(
        ask(&kernel, &worker(A), "1", "Second?"),
        "has already asked 1 question at epoch 1",
    );
}

/// Someone who is not the holder is refused, and writes nothing.
#[test]
fn a_non_holder_cannot_ask() {
    let kernel = claimed();
    match ask(&kernel, &worker(B), "1", "Can I park this?") {
        Err(Error::Denied(why)) => assert_eq!(
            why.to_string(),
            "acme#1 is held by worker-1 as urn:iki:gonk:client:aaaa, and this capability does \
             not act as that principal: a question is asked by the claim's holder, so nothing \
             was written. Write an ordinary comment instead, or claim the item once it is free \
             and ask then"
        ),
        other => panic!("expected Denied, got {other:?}"),
    }
    assert!(awaiting(&kernel).is_null());
    assert!(questions(&kernel).is_empty());
}

/// An old epoch is refused.
#[test]
fn an_old_epoch_cannot_ask() {
    let kernel = claimed();
    conflict(ask(&kernel, &worker(A), "7", "Stale?"), "not epoch 7");
    assert!(awaiting(&kernel).is_null());
}

/// `asks=true` without `epoch=` is refused.
#[test]
fn asking_needs_an_epoch() {
    let kernel = claimed();
    match comment(&kernel, &worker(A), &[("content", "?"), ("asks", "true")]) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "epoch");
            assert_eq!(
                detail,
                "a question is asked by the claim's holder at its epoch: send `epoch=<n>` with \
                 `asks=true`, and nothing was written"
            );
        }
        other => panic!("expected InvalidArgument, got {other:?}"),
    }
}

/// Asking while handed back is refused.
#[test]
fn asking_while_handed_back_is_refused() {
    let kernel = claimed();
    comment(
        &kernel,
        &worker(A),
        &[("content", "Evidence: CI green"), ("handback", "true")],
    )
    .unwrap();
    let said = conflict(ask(&kernel, &worker(A), "1", "And?"), "handed back");
    assert_eq!(
        said,
        "acme#1 is handed back, awaiting the dispatcher; a question needs a claim that is still \
         working, so nothing was written. Wait for the dispatcher to answer the hand-back, then \
         ask if the claim is still working"
    );
    assert_eq!(awaiting(&kernel), "dispatcher");
    assert!(questions(&kernel).is_empty());
}

fn withdrawn(kernel: &Kernel) {
    let asked = questions(kernel);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["state"], "withdrawn");
    let plain = source(kernel, &at("item:1"), &[]);
    assert!(
        plain.contains("question from worker-1 at epoch 1, withdrawn, no longer waiting"),
        "{plain}"
    );
}

/// A hand-back replaces a waiting question.
#[test]
fn a_handback_ends_the_question() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    comment(
        &kernel,
        &worker(A),
        &[("content", "Giving up"), ("handback", "true")],
    )
    .unwrap();
    assert_eq!(awaiting(&kernel), "dispatcher");
    withdrawn(&kernel);
}

/// A release by the holder ends the question.
#[test]
fn a_release_ends_the_question() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    try_as(
        &kernel,
        &worker(A),
        Verb::Delete,
        &at("claim"),
        &[("item", "1"), ("from", "worker-1")],
    )
    .unwrap();
    assert!(awaiting(&kernel).is_null());
    withdrawn(&kernel);
}

/// A takeover ends the question.
#[test]
fn a_takeover_ends_the_question() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    // The fixture clock advances a second per reading, so the lease has run out by now.
    source(&kernel, &at("items"), &[]);
    claim(
        &kernel,
        &worker(B),
        &[
            ("content", "worker-2"),
            ("takeover", "true"),
            ("from", "worker-1"),
        ],
    )
    .unwrap();
    assert_eq!(epoch(&kernel), Some(2));
    assert!(awaiting(&kernel).is_null());
    withdrawn(&kernel);
}

/// A close ends the question.
#[test]
fn a_close_ends_the_question() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    sink(&kernel, &at("close"), &[("item", "1")]);
    assert!(awaiting(&kernel).is_null());
    withdrawn(&kernel);
}

/// A reopen leaves the item awaiting nobody and the question withdrawn.
#[test]
fn a_reopen_ends_the_question() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    sink(&kernel, &at("close"), &[("item", "1")]);
    sink(&kernel, &at("reopen"), &[("item", "1")]);
    assert!(awaiting(&kernel).is_null());
    withdrawn(&kernel);
}

/// ★ A dispatcher's ordinary comment leaves the question waiting, and says how to answer.
#[test]
fn a_dispatchers_remark_leaves_the_question_waiting() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let answer = comment(&kernel, &dispatcher(), &[("content", "Looking tomorrow")]).unwrap();
    assert!(
        answer.trim_end().ends_with(
            "; the question is still waiting: a comment does not answer it, and a release, \
             close or hand-back ends it"
        ),
        "{answer}"
    );
    assert!(!answer.contains("cleared-awaiting"), "{answer}");
    assert_eq!(awaiting(&kernel), "person");
    assert_eq!(questions(&kernel)[0]["state"], "waiting");
    // Nor does a worker's `rejects=true`.
    comment(
        &kernel,
        &worker(A),
        &[("content", "no"), ("rejects", "true")],
    )
    .unwrap();
    assert_eq!(awaiting(&kernel), "person");
}

/// And it still clears a hand-back, as before.
#[test]
fn a_dispatchers_remark_still_clears_a_handback() {
    let kernel = claimed();
    comment(
        &kernel,
        &worker(A),
        &[("content", "Evidence"), ("handback", "true")],
    )
    .unwrap();
    let answer = comment(&kernel, &dispatcher(), &[("content", "Not yet")]).unwrap();
    assert!(answer.trim_end().ends_with(" cleared-awaiting"), "{answer}");
    assert!(awaiting(&kernel).is_null());
}

/// ★ A renewal at the same epoch succeeds after the lease has expired, while the question
/// waits: the loop renews first on resume.
#[test]
fn a_renewal_after_the_lease_expired_succeeds() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    // A second per reading: the one-second lease has expired.
    source(&kernel, &at("items"), &[]);
    let lease_was = item_json(&kernel)["item"]["claim"]["expires"].clone();
    claim(
        &kernel,
        &worker(A),
        &[
            ("content", "worker-1"),
            ("renew", "true"),
            ("epoch", "1"),
            ("lease", "30m"),
        ],
    )
    .unwrap();
    assert_eq!(epoch(&kernel), Some(1));
    assert_eq!(holder(&kernel), "worker-1");
    assert_ne!(item_json(&kernel)["item"]["claim"]["expires"], lease_was);
    assert_eq!(awaiting(&kernel), "person");
}

/// `questions_per_epoch(0)` turns asking off, and the refusal says so in words.
#[test]
fn a_host_that_takes_no_questions_says_so() {
    let store = DurableStore::in_memory().unwrap();
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            ikigai_ledger::SpaceConfig::default().questions_per_epoch(0),
        )) as Arc<dyn Space>,
    ]);
    let kernel = with_item(
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default())),
    );
    claim(&kernel, &worker(A), &[("content", "worker-1")]).unwrap();
    let said = conflict(ask(&kernel, &worker(A), "1", "First?"), "questions");
    assert_eq!(
        said,
        "this host does not take questions, so nothing was written on acme#1; hand the item \
         back instead"
    );
    assert!(awaiting(&kernel).is_null());
    assert!(questions(&kernel).is_empty());
}

/// ★ A question a hand-back withdrew stays withdrawn, even when a later question at the same
/// epoch sets the item awaiting a person again (review of PR 198, point 1).
#[test]
fn a_withdrawn_question_stays_withdrawn_after_a_later_one() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "First?").unwrap();
    comment(
        &kernel,
        &worker(A),
        &[("content", "Evidence"), ("handback", "true")],
    )
    .unwrap();
    // The dispatcher's remark clears the hand-back; the claim is still at epoch 1.
    comment(&kernel, &dispatcher(), &[("content", "Keep going")]).unwrap();
    assert!(awaiting(&kernel).is_null());
    ask(&kernel, &worker(A), "1", "Second?").unwrap();
    assert_eq!(epoch(&kernel), Some(1));
    let asked = questions(&kernel);
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0]["text"], "First?");
    assert_eq!(asked[0]["state"], "withdrawn");
    assert_eq!(asked[1]["text"], "Second?");
    assert_eq!(asked[1]["state"], "waiting");
    let plain = source(&kernel, &at("item:1"), &[]);
    let first = plain.find("First?").expect("the first question");
    let second = plain.find("Second?").expect("the second question");
    let withdrawn = "question from worker-1 at epoch 1, withdrawn, no longer waiting for an answer";
    let waiting = "question from worker-1 at epoch 1, waiting for an answer";
    let at_withdrawn = plain.find(withdrawn).expect(&plain);
    let at_waiting = plain.find(waiting).expect(&plain);
    // Each question's state line comes right before its text.
    assert!(
        at_withdrawn < first && first < at_waiting && at_waiting < second,
        "{plain}"
    );
    assert_eq!(plain.matches(waiting).count(), 1, "{plain}");
}

/// The JSON answer of a comment that leaves a question waiting says so in `question`, a field
/// missing on every other comment's answer.
#[test]
fn a_remark_answers_in_json_that_the_question_still_waits() {
    let kernel = claimed();
    let json = |who: &Capability, text: &str| -> serde_json::Value {
        serde_json::from_str(
            &comment(
                &kernel,
                who,
                &[("content", text), ("as", "application/json")],
            )
            .unwrap(),
        )
        .unwrap()
    };
    let before = json(&dispatcher(), "Before any question");
    assert!(before.get("question").is_none(), "{before}");
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let remark = json(&dispatcher(), "Looking tomorrow");
    assert_eq!(
        remark["question"],
        "the question is still waiting: a comment does not answer it, and a release, close or \
         hand-back ends it"
    );
    assert!(remark.get("handback").is_none(), "{remark}");
    let ask_answer: serde_json::Value = serde_json::from_str(
        &comment(
            &kernel,
            &worker(A),
            &[
                ("content", "Another?"),
                ("asks", "true"),
                ("epoch", "1"),
                ("as", "application/json"),
            ],
        )
        .unwrap(),
    )
    .unwrap();
    assert!(ask_answer.get("question").is_none(), "{ask_answer}");
}

/// `note answers=` is refused until the next step records answers, and writes nothing.
#[test]
fn a_note_cannot_answer_yet() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let iri = questions(&kernel)[0]["id"].as_str().unwrap().to_string();
    let before = comment_count(&kernel);
    match try_as(
        &kernel,
        &dispatcher(),
        Verb::Sink,
        &at("note"),
        &[
            ("item", "1"),
            ("epoch", "1"),
            ("content", "Keep it"),
            ("answers", &iri),
        ],
    ) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "answers");
            assert_eq!(
                detail,
                "this version of the ledger cannot record an answer to a question, so nothing \
                 was written; the question is still waiting, and a release, close or hand-back \
                 ends it"
            );
        }
        other => panic!("expected InvalidArgument, got {other:?}"),
    }
    assert_eq!(comment_count(&kernel), before);
    assert_eq!(awaiting(&kernel), "person");
}

// ------------------------------------------------- what an older host leaves behind

fn raw_update(kernel: &Kernel, update: &str) {
    sink(kernel, "urn:iki:store:update", &[("content", update)]);
}

fn item_iri(kernel: &Kernel) -> String {
    item_json(kernel)["item"]["iri"]
        .as_str()
        .expect("the item's IRI")
        .to_string()
}

/// What a 0.28.1 release leaves: the claim gone, the epoch kept, `awaiting person` kept.
fn leave_a_release(kernel: &Kernel) {
    let item = item_iri(kernel);
    for p in [
        "claimedBy",
        "claimPrincipal",
        "claimedAt",
        "lease",
        "leaseExpires",
        "claimKind",
    ] {
        raw_update(
            kernel,
            &format!("DELETE WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}{p}> ?o }} }}"),
        );
    }
    assert!(item_json(kernel)["item"]["claim"].is_null());
    assert_eq!(awaiting(kernel), "person");
}

/// What a 0.28.1 takeover leaves: a new holder at the next epoch, `awaiting person` kept.
fn leave_a_takeover(kernel: &Kernel) {
    let item = item_iri(kernel);
    raw_update(
        kernel,
        &format!(
            "DELETE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}claimedBy> ?h ; <{NS}claimEpoch> ?e ; \
             <{NS}claimPrincipal> ?p }} }} \
             INSERT {{ GRAPH <{LIVE}> {{ <{item}> <{NS}claimedBy> \"worker-2\" ; \
             <{NS}claimEpoch> 2 ; <{NS}claimPrincipal> <{B}> }} }} \
             WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}claimedBy> ?h ; <{NS}claimEpoch> ?e ; \
             <{NS}claimPrincipal> ?p }} }}"
        ),
    );
    assert_eq!(holder(kernel), "worker-2");
    assert_eq!(epoch(kernel), Some(2));
    assert_eq!(awaiting(kernel), "person");
}

/// ★ Upgrade: a first claim of an item an older host released while a question waited
/// clears the leftover `awaiting person` in the claim's own update.
#[test]
fn upgrade_a_first_claim_clears_a_wait_an_older_release_left() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    leave_a_release(&kernel);
    claim(&kernel, &worker(B), &[("content", "worker-2")]).unwrap();
    assert_eq!(epoch(&kernel), Some(2));
    assert!(awaiting(&kernel).is_null());
    withdrawn(&kernel);
}

/// ★ Upgrade: a dispatcher's comment on an item an older host released while a question
/// waited clears the wait, since no question is really waiting.
#[test]
fn upgrade_a_remark_clears_a_wait_an_older_release_left() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    leave_a_release(&kernel);
    let answer = comment(&kernel, &dispatcher(), &[("content", "Free again")]).unwrap();
    assert!(answer.trim_end().ends_with(" cleared-awaiting"), "{answer}");
    assert!(awaiting(&kernel).is_null());
    withdrawn(&kernel);
}

/// ★ Upgrade: after an older host's takeover, the new claim's item awaits a person with no
/// question waiting. A dispatcher's comment clears it, as any wait it clears.
#[test]
fn upgrade_a_remark_clears_a_wait_an_older_takeover_left() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    leave_a_takeover(&kernel);
    withdrawn(&kernel);
    let answer = comment(&kernel, &dispatcher(), &[("content", "Over to you")]).unwrap();
    assert!(answer.trim_end().ends_with(" cleared-awaiting"), "{answer}");
    assert!(!answer.contains("still waiting"), "{answer}");
    assert!(awaiting(&kernel).is_null());
    assert_eq!(holder(&kernel), "worker-2");
}

/// Upgrade: the new holder after an older takeover may ask; its question waits.
#[test]
fn upgrade_the_new_holder_after_an_older_takeover_may_ask() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    leave_a_takeover(&kernel);
    ask(&kernel, &worker(B), "2", "And now?").unwrap();
    let asked = questions(&kernel);
    assert_eq!(asked[0]["state"], "withdrawn");
    assert_eq!(asked[1]["state"], "waiting");
    assert_eq!(asked[1]["holder"], "worker-2");
}

// ---------------------------------------- the write's own guards, between read and write

/// What changes between the ask's checks and its update.
#[derive(Clone, Copy, Debug)]
enum Between {
    Close,
    Handback,
    Release,
    Takeover,
    Principal,
}

/// Wraps the store so that, right before the ask's update reaches it, `Between` lands: the
/// interleaving two concurrent requests produce at the ask's await points, forced.
struct Interleave {
    store: Arc<dyn Space>,
    kernel: Arc<OnceLock<Kernel>>,
    armed: Arc<Mutex<Option<Between>>>,
}

struct BeforeTheAsk {
    endpoint: Arc<dyn Endpoint>,
    kernel: Arc<OnceLock<Kernel>>,
    armed: Arc<Mutex<Option<Between>>>,
}

impl Space for Interleave {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let kernel = Arc::clone(&self.kernel);
        let armed = Arc::clone(&self.armed);
        self.store
            .resolve(request, scope)
            .map_endpoint(move |endpoint| {
                Arc::new(BeforeTheAsk {
                    endpoint,
                    kernel,
                    armed,
                }) as Arc<dyn Endpoint>
            })
    }
}

fn request(verb: Verb, iri: &str, args: &[(&str, &str)]) -> Request {
    args.iter().fold(
        Request::new(verb, Iri::parse(iri).expect("an IRI")),
        |request, (name, value)| request.with_arg(*name, ArgRef::Inline(value.as_bytes().to_vec())),
    )
}

#[async_trait]
impl Endpoint for BeforeTheAsk {
    async fn invoke(&self, inv: &Invocation<'_>) -> ikigai_core::Result<Representation> {
        let the_ask = inv.request.target.as_str() == "urn:iki:store:graph-update"
            && inv
                .inline_str("content")
                .map(|u| u.contains("questionsAsked"))
                .unwrap_or(false);
        let between = if the_ask {
            self.armed.lock().unwrap().take()
        } else {
            None
        };
        if let Some(between) = between {
            let kernel = self.kernel.get().expect("the race kernel");
            let (who, verb, target, args): (Capability, Verb, String, Vec<(&str, String)>) =
                match between {
                    Between::Close => (
                        Capability::root(),
                        Verb::Sink,
                        at("close"),
                        vec![("item", "1".into())],
                    ),
                    Between::Handback => (
                        worker(A),
                        Verb::Sink,
                        at("comment"),
                        vec![
                            ("item", "1".into()),
                            ("content", "Evidence".into()),
                            ("handback", "true".into()),
                        ],
                    ),
                    Between::Release => (
                        worker(A),
                        Verb::Delete,
                        at("claim"),
                        vec![("item", "1".into()), ("from", "worker-1".into())],
                    ),
                    Between::Takeover => (
                        worker(B),
                        Verb::Sink,
                        at("claim"),
                        vec![
                            ("item", "1".into()),
                            ("content", "worker-2".into()),
                            ("takeover", "true".into()),
                            ("from", "worker-1".into()),
                        ],
                    ),
                    Between::Principal => (
                        Capability::root(),
                        Verb::Sink,
                        "urn:iki:store:update".to_string(),
                        vec![(
                            "content",
                            format!(
                                "DELETE {{ GRAPH <{LIVE}> {{ ?i <{NS}claimPrincipal> ?p }} }} \
                                 INSERT {{ GRAPH <{LIVE}> {{ ?i <{NS}claimPrincipal> <{B}> }} }} \
                                 WHERE {{ GRAPH <{LIVE}> {{ ?i <{NS}claimPrincipal> ?p }} }}"
                            ),
                        )],
                    ),
                };
            let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
            kernel
                .issue(request(verb, &target, &args), &who)
                .await
                .unwrap_or_else(|e| panic!("{between:?} between the read and the ask: {e}"));
        }
        self.endpoint.invoke(inv).await
    }

    fn name(&self) -> &str {
        self.endpoint.name()
    }

    fn describe(&self) -> ikigai_core::Description {
        self.endpoint.describe()
    }
}

/// Ask with `between` landing after the ask's checks and before its update: the update's own
/// guard refuses it, and neither the question nor `awaiting person` is written.
fn ask_with_a_change_between(between: Between) -> Arc<OnceLock<Kernel>> {
    let armed = Arc::new(Mutex::new(None));
    let cell = Arc::new(OnceLock::new());
    let store = Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(Interleave {
            store,
            kernel: Arc::clone(&cell),
            armed: Arc::clone(&armed),
        }) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default()));
    assert!(cell.set(kernel).is_ok());
    let kernel = cell.get().unwrap();
    sink(kernel, &at("append"), &[("content", "Fix the widget")]);
    claim(
        kernel,
        &worker(A),
        &[("content", "worker-1"), ("lease", "1s")],
    )
    .unwrap();
    *armed.lock().unwrap() = Some(between);
    let refused = ask(kernel, &worker(A), "1", "Raced?");
    assert!(armed.lock().unwrap().is_none(), "{between:?} never ran");
    assert!(refused.is_err(), "{between:?}: the ask landed: {refused:?}");
    assert!(questions(kernel).is_empty(), "{between:?}");
    let bodies: Vec<_> = item_json(kernel)["item"]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["text"].clone())
        .collect();
    assert!(
        !bodies.contains(&"Raced?".into()),
        "{between:?}: {bodies:?}"
    );
    assert_ne!(awaiting(kernel), "person", "{between:?}");
    cell
}

#[test]
fn a_close_between_the_read_and_the_ask_writes_nothing() {
    ask_with_a_change_between(Between::Close);
}

#[test]
fn a_handback_between_the_read_and_the_ask_writes_nothing() {
    let cell = ask_with_a_change_between(Between::Handback);
    assert_eq!(awaiting(cell.get().unwrap()), "dispatcher");
}

#[test]
fn a_release_between_the_read_and_the_ask_writes_nothing() {
    ask_with_a_change_between(Between::Release);
}

#[test]
fn a_takeover_between_the_read_and_the_ask_writes_nothing() {
    let cell = ask_with_a_change_between(Between::Takeover);
    assert_eq!(holder(cell.get().unwrap()), "worker-2");
}

#[test]
fn a_changed_principal_between_the_read_and_the_ask_writes_nothing() {
    ask_with_a_change_between(Between::Principal);
}
