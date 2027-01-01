//! **An agent asks a person a question and keeps its claim** (ledger #5261, step 1 of the
//! design in `docs/design/question.md`).
//!
//! - `comment asks=true epoch=<n>` writes the question and `ledger:awaiting
//!   <urn:iki:ledger:awaiting:person>` in one update; the claim and its epoch do not change;
//! - only the holder at the current epoch may ask, at most 2 times per epoch, counted in the
//!   update's own WHERE;
//! - asking while handed back is refused; a hand-back, release, takeover, close or reopen ends
//!   the question; a dispatcher's ordinary comment does not.
//!
//! And step 2 (ledger #5262), at the end of this file: `note answers=<question>` answers a
//! question, once, and tells its holder; the feed holds `asked` and `answered`.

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
            "; the question is still waiting: a comment does not answer it, a note with \
             answers=<question> does, and a release, close or hand-back ends it"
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
        "the question is still waiting: a comment does not answer it, a note with \
         answers=<question> does, and a release, close or hand-back ends it"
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
#[derive(Clone, Debug)]
enum Between {
    /// Another answer to the question (ledger #5262), by the dispatcher.
    Answer(String),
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
        // The ask's update, or an answer's (ledger #5262).
        let the_ask = inv.request.target.as_str() == "urn:iki:store:graph-update"
            && inv
                .inline_str("content")
                .map(|u| u.contains("questionsAsked") || u.contains(&format!("{NS}answers> <")))
                .unwrap_or(false);
        let between = if the_ask {
            self.armed.lock().unwrap().take()
        } else {
            None
        };
        if let Some(between) = between {
            let kernel = self.kernel.get().expect("the race kernel");
            let (who, verb, target, args): (Capability, Verb, String, Vec<(&str, String)>) =
                match &between {
                    Between::Answer(question) => (
                        dispatcher(),
                        Verb::Sink,
                        at("note"),
                        vec![
                            ("item", "1".into()),
                            ("epoch", "1".into()),
                            ("content", "The other answer".into()),
                            ("answers", question.clone()),
                        ],
                    ),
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
    *armed.lock().unwrap() = Some(between.clone());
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

// ------------------------------------------------- step 2: answering (ledger #5262)

/// `note answers=<question> epoch=<n>` as `who`.
fn answer(
    kernel: &Kernel,
    who: &Capability,
    epoch: &str,
    question: &str,
    text: &str,
) -> Result<String, Error> {
    answer_on(kernel, who, "1", epoch, question, text)
}

fn answer_on(
    kernel: &Kernel,
    who: &Capability,
    item: &str,
    epoch: &str,
    question: &str,
    text: &str,
) -> Result<String, Error> {
    try_as(
        kernel,
        who,
        Verb::Sink,
        &at("note"),
        &[
            ("item", item),
            ("epoch", epoch),
            ("content", text),
            ("answers", question),
        ],
    )
}

/// The IRIs of the item's questions, oldest first.
fn question_iris(kernel: &Kernel) -> Vec<String> {
    questions(kernel)
        .iter()
        .map(|q| q["id"].as_str().expect("an IRI").to_string())
        .collect()
}

/// The notes that answer a question, as the item's JSON lists them.
fn answers(kernel: &Kernel) -> Vec<serde_json::Value> {
    item_json(kernel)["item"]["comments"]
        .as_array()
        .expect("comments")
        .iter()
        .filter(|c| c.get("answers").is_some())
        .cloned()
        .collect()
}

/// When the item's wait was last set or cleared (`ledger:awaitingAt`), as the store holds it.
fn awaiting_at(kernel: &Kernel) -> String {
    let item = item_iri(kernel);
    let rows = select(
        kernel,
        &format!("SELECT ?at WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}awaitingAt> ?at }} }}"),
    );
    let at = rows
        .split(|c: char| c == '"' || c.is_whitespace())
        .filter(|w| w.starts_with("20") && w.contains('T'))
        .collect::<Vec<_>>();
    assert_eq!(at.len(), 1, "{rows}");
    at[0].replace(".000Z", "Z")
}

/// The feed's entries, as JSON.
fn feed(kernel: &Kernel) -> Vec<serde_json::Value> {
    let text = source(kernel, &at("transition"), &[("as", "application/json")]);
    let doc: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    doc["entries"].as_array().expect("entries").clone()
}

fn feed_kinds(kernel: &Kernel) -> Vec<String> {
    feed(kernel)
        .iter()
        .map(|e| e["kind"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn invalid_answers(result: Result<String, Error>) -> String {
    match result {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "answers", "{detail}");
            detail
        }
        other => panic!("expected InvalidArgument on answers, got {other:?}"),
    }
}

/// ★ THE ACCEPTANCE TEST of step 2. The dispatcher's answer is a note to the holder at the
/// question's epoch, linked with `ledger:answers`, and it ends the wait. The holder reads it.
/// A second answer is a Conflict naming who answered and when, and writes nothing. The feed
/// holds `asked`, then `answered`.
#[test]
fn the_first_answer_clears_and_reaches_the_holder() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Keep the old column?").unwrap();
    let question = question_iris(&kernel).remove(0);
    let said = answer(
        &kernel,
        &dispatcher(),
        "1",
        &question,
        "Keep it for one release.",
    )
    .unwrap();
    assert!(
        said.starts_with(
            "note to worker-1 at epoch 1, sent under the dispatcher grant on acme#1 (urn:iki:"
        ),
        "{said}"
    );
    assert!(
        said.ends_with(&format!("), answering the question {question}\n")),
        "{said}"
    );
    // The wait is over; the claim, its holder and its epoch are as they were.
    assert!(awaiting(&kernel).is_null());
    assert_eq!(holder(&kernel), "worker-1");
    assert_eq!(epoch(&kernel), Some(1));
    // The note is addressed to the holder at the question's epoch and names the question.
    let notes = answers(&kernel);
    assert_eq!(notes.len(), 1);
    let note = &notes[0];
    assert_eq!(note["kind"], "note");
    assert_eq!(note["to"]["holder"], "worker-1");
    assert_eq!(note["to"]["principal"], A);
    assert_eq!(note["epoch"], 1);
    assert_eq!(note["answers"], question.as_str());
    assert_eq!(note["grant"], "urn:cap:ledger:close:acme");
    // The question is answered, and says by whom, when and under which grant.
    let asked = &questions(&kernel)[0];
    assert_eq!(asked["state"], "answered");
    assert_eq!(asked["answer"]["note"], note["id"]);
    assert_eq!(asked["answer"]["by"], D);
    assert_eq!(asked["answer"]["at"], note["time"]);
    assert_eq!(asked["answer"]["grant"], "urn:cap:ledger:close:acme");
    // The holder reads it as its own note, at its epoch.
    let mine = try_as(
        &kernel,
        &worker(A),
        Verb::Source,
        &at("item:1:notes"),
        &[("epoch", "1")],
    )
    .unwrap();
    assert!(
        mine.starts_with("acme#1: 1 note to worker-1 at epoch 1:\n"),
        "{mine}"
    );
    assert!(
        mine.contains(&format!("  answers question: {question}\n")),
        "{mine}"
    );
    assert!(mine.contains("Keep it for one release."), "{mine}");
    // The item's text says it in words.
    let plain = source(&kernel, &at("item:1"), &[]);
    let time = note["time"].as_str().unwrap();
    assert!(
        plain.contains(&format!(
            "    question from worker-1 at epoch 1, answered by {D} at {time} under the \
             dispatcher grant\n"
        )),
        "{plain}"
    );
    assert!(
        plain.contains(&format!("  answers question: {question}\n")),
        "{plain}"
    );
    // The Turtle face carries the link.
    let turtle = source(&kernel, &at("item:1"), &[("as", "text/turtle")]);
    assert!(turtle.contains("answers"), "{turtle}");
    // A second answer is a Conflict naming who answered and when, and writes nothing.
    let before = comment_count(&kernel);
    let feed_before = feed(&kernel).len();
    let refused = conflict(
        answer(&kernel, &dispatcher(), "1", &question, "Actually, drop it."),
        "already answered",
    );
    assert_eq!(
        refused,
        format!(
            "acme#1's question {question} was already answered by {D} at {time}, so nothing \
             was written; the first answer stands. Send a note without `answers=` to add to it"
        )
    );
    assert_eq!(comment_count(&kernel), before);
    assert_eq!(feed(&kernel).len(), feed_before);
    // The feed holds `asked`, then `answered`, each at epoch 1 and by its writer.
    let entries = feed(&kernel);
    let kinds: Vec<_> = entries.iter().map(|e| e["kind"].clone()).collect();
    assert_eq!(kinds, ["filed", "claimed", "asked", "answered"]);
    assert_eq!(entries[2]["event"], question.as_str());
    assert_eq!(entries[2]["epoch"], 1);
    assert_eq!(entries[2]["principal"], A);
    assert_eq!(entries[3]["event"], note["id"]);
    assert_eq!(entries[3]["epoch"], 1);
    assert_eq!(entries[3]["principal"], D);
    let text = source(&kernel, &at("transition"), &[]);
    assert!(text.contains("  asked  "), "{text}");
    assert!(text.contains("  answered  "), "{text}");
}

/// ★ Rule 1: two questions share the one wait. Answering either first leaves `awaiting` as it
/// was and writes one `answered` entry; answering the other ends the wait, and the holder
/// reads both answers.
#[test]
fn two_questions_wait_until_both_are_answered_in_either_order() {
    for first in [0, 1] {
        let kernel = claimed();
        ask(&kernel, &worker(A), "1", "First?").unwrap();
        ask(&kernel, &worker(A), "1", "Second?").unwrap();
        let iris = question_iris(&kernel);
        let (one, other) = (&iris[first], &iris[1 - first]);
        let at_was = awaiting_at(&kernel);
        answer(&kernel, &dispatcher(), "1", one, "Answer one").unwrap();
        assert_eq!(awaiting(&kernel), "person", "first={first}");
        assert_eq!(awaiting_at(&kernel), at_was, "first={first}");
        assert_eq!(
            feed_kinds(&kernel),
            ["filed", "claimed", "asked", "asked", "answered"],
            "first={first}"
        );
        let states: Vec<_> = questions(&kernel)
            .iter()
            .map(|q| q["state"].clone())
            .collect();
        let mut want = vec!["waiting", "waiting"];
        want[first] = "answered";
        assert_eq!(states, want, "first={first}");
        // The one still waiting can still be answered, and that ends the wait.
        answer(&kernel, &dispatcher(), "1", other, "Answer two").unwrap();
        assert!(awaiting(&kernel).is_null(), "first={first}");
        assert_eq!(
            feed_kinds(&kernel),
            ["filed", "claimed", "asked", "asked", "answered", "answered"],
            "first={first}"
        );
        assert!(questions(&kernel).iter().all(|q| q["state"] == "answered"));
        let mine = try_as(
            &kernel,
            &worker(A),
            Verb::Source,
            &at("item:1:notes"),
            &[("epoch", "1")],
        )
        .unwrap();
        assert!(
            mine.starts_with("acme#1: 2 notes to worker-1 at epoch 1:\n"),
            "{mine}"
        );
        assert!(
            mine.contains("Answer one") && mine.contains("Answer two"),
            "{mine}"
        );
    }
}

/// Rule 1: a withdrawn question counts as settled, not as answered. A question a hand-back
/// withdrew, then a dispatcher's remark and a later question: answering the later one ends
/// the wait, and the withdrawn one stays withdrawn.
#[test]
fn a_withdrawn_question_does_not_hold_the_wait() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "First?").unwrap();
    comment(
        &kernel,
        &worker(A),
        &[("content", "Evidence"), ("handback", "true")],
    )
    .unwrap();
    comment(&kernel, &dispatcher(), &[("content", "Keep going")]).unwrap();
    ask(&kernel, &worker(A), "1", "Second?").unwrap();
    let iris = question_iris(&kernel);
    answer(&kernel, &dispatcher(), "1", &iris[1], "Yes").unwrap();
    assert!(awaiting(&kernel).is_null());
    let states: Vec<_> = questions(&kernel)
        .iter()
        .map(|q| q["state"].clone())
        .collect();
    assert_eq!(states, ["withdrawn", "answered"]);
}

/// ★ Two answers to the two questions, racing: both land, and the wait clears exactly once,
/// in the update of whichever lands second.
#[test]
fn two_answers_to_two_questions_racing_both_land_and_clear_once() {
    for round in 0..4 {
        let kernel = Arc::new(claimed());
        ask(&kernel, &worker(A), "1", "First?").unwrap();
        ask(&kernel, &worker(A), "1", "Second?").unwrap();
        let handles: Vec<_> = question_iris(&kernel)
            .into_iter()
            .map(|question| {
                let kernel = Arc::clone(&kernel);
                std::thread::spawn(move || {
                    answer(&kernel, &dispatcher(), "1", &question, "Racing").map(|_| ())
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap().unwrap();
        }
        assert!(awaiting(&kernel).is_null(), "round {round}");
        assert_eq!(answers(&kernel).len(), 2, "round {round}");
        assert!(questions(&kernel).iter().all(|q| q["state"] == "answered"));
        assert_eq!(
            feed_kinds(&kernel),
            ["filed", "claimed", "asked", "asked", "answered", "answered"],
            "round {round}"
        );
        // Exactly one update cleared it: the one that committed second, whose `answered` entry
        // is last in the feed (commit order, which need not be the order of the two times).
        let last = feed(&kernel).last().unwrap()["event"].clone();
        let clearing = answers(&kernel)
            .into_iter()
            .find(|n| n["id"] == last)
            .expect("the last entry's note");
        let time = clearing["time"].as_str().unwrap().replace(".000Z", "Z");
        assert_eq!(awaiting_at(&kernel), time, "round {round}");
    }
}

/// ★ A second answer writes nothing, also when many race to one question: exactly one lands.
#[test]
fn racing_answers_to_one_question_write_one() {
    let kernel = Arc::new(claimed());
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let question = question_iris(&kernel).remove(0);
    let handles: Vec<_> = (0..8)
        .map(|n| {
            let kernel = Arc::clone(&kernel);
            let question = question.clone();
            std::thread::spawn(move || {
                answer(
                    &kernel,
                    &dispatcher(),
                    "1",
                    &question,
                    &format!("Answer {n}"),
                )
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    for refused in results.into_iter().filter(Result::is_err) {
        conflict(refused, "was already answered by");
    }
    assert_eq!(answers(&kernel).len(), 1);
    assert_eq!(
        feed_kinds(&kernel),
        ["filed", "claimed", "asked", "answered"]
    );
    assert!(awaiting(&kernel).is_null());
}

/// An answer to a withdrawn question is refused, and writes nothing.
#[test]
fn an_answer_to_a_withdrawn_question_is_refused() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let question = question_iris(&kernel).remove(0);
    // A hand-back withdraws it and keeps the claim, so the note's epoch is still current.
    comment(
        &kernel,
        &worker(A),
        &[("content", "Giving up"), ("handback", "true")],
    )
    .unwrap();
    let before = comment_count(&kernel);
    let said = conflict(
        answer(&kernel, &dispatcher(), "1", &question, "Too late"),
        "withdrawn",
    );
    assert_eq!(
        said,
        format!(
            "acme#1's question {question} was withdrawn and no longer waits for an answer: a \
             hand-back, release, takeover, close or reopen ended it, so nothing was written. \
             Send a note without `answers=` to add to the record"
        )
    );
    assert_eq!(comment_count(&kernel), before);
    assert_eq!(awaiting(&kernel), "dispatcher");
    assert!(!feed_kinds(&kernel).contains(&"answered".to_string()));
}

/// An answer to a comment that is not a question, to another item's question, or to an IRI
/// that names nothing, is refused, and writes nothing.
#[test]
fn an_answer_to_what_is_not_this_items_question_is_refused() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    comment(&kernel, &worker(A), &[("content", "Just a remark")]).unwrap();
    let remark = item_json(&kernel)["item"]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["text"] == "Just a remark")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    // A second item, claimed and asked about by worker-2.
    sink(&kernel, &at("append"), &[("content", "Another")]);
    try_as(
        &kernel,
        &worker(B),
        Verb::Sink,
        &at("claim"),
        &[("item", "2"), ("content", "worker-2")],
    )
    .unwrap();
    try_as(
        &kernel,
        &worker(B),
        Verb::Sink,
        &at("comment"),
        &[
            ("item", "2"),
            ("content", "Over there?"),
            ("asks", "true"),
            ("epoch", "1"),
        ],
    )
    .unwrap();
    let theirs = serde_json::from_str::<serde_json::Value>(&source(
        &kernel,
        &at("item:2"),
        &[("as", "application/json")],
    ))
    .unwrap()["item"]["comments"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let before = comment_count(&kernel);
    assert_eq!(
        invalid_answers(answer(&kernel, &dispatcher(), "1", &remark, "No")),
        format!(
            "`{remark}` is a comment on acme#1 but not a question, so nothing was written; \
             send the note without `answers=` to add to the record"
        )
    );
    assert_eq!(
        invalid_answers(answer(&kernel, &dispatcher(), "1", &theirs, "No")),
        format!(
            "`{theirs}` is a question on another item, not on acme#1, so nothing was written; \
             answer it with a note on its own item"
        )
    );
    let nothing = "urn:iki:ledger:acme:comment:nothing";
    assert_eq!(
        invalid_answers(answer(&kernel, &dispatcher(), "1", nothing, "No")),
        format!(
            "`{nothing}` is not a question on acme#1, so nothing was written; `answers=` takes \
             the IRI of a question on the item, as its detail lists it"
        )
    );
    assert_eq!(comment_count(&kernel), before);
    assert_eq!(awaiting(&kernel), "person");
    assert!(answers(&kernel).is_empty());
}

/// A caller without the close or write grant, or without a principal, is refused; the write
/// grant with a principal may answer, and the faces say which grant.
#[test]
fn only_a_dispatcher_with_a_principal_answers() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let question = question_iris(&kernel).remove(0);
    // The holder itself, under the comment grant: no close or write grant.
    match answer(&kernel, &worker(A), "1", &question, "Answering myself") {
        Err(Error::Denied(_)) => {}
        other => panic!("expected Denied, got {other:?}"),
    }
    // The close grant without a principal.
    match answer(
        &kernel,
        &grant(&["read", "comment", "close"]),
        "1",
        &question,
        "Nobody",
    ) {
        Err(Error::Denied(why)) => assert!(
            why.to_string()
                .starts_with("a dispatch note needs a principal"),
            "{why}"
        ),
        other => panic!("expected Denied, got {other:?}"),
    }
    assert_eq!(awaiting(&kernel), "person");
    assert!(answers(&kernel).is_empty());
    // The write grant with a principal answers, and every face names that grant.
    let writer = grant(&["read", "write"]).with_principal(B).unwrap();
    let said = answer(&kernel, &writer, "1", &question, "From the writer").unwrap();
    assert!(
        said.starts_with("note to worker-1 at epoch 1, sent under the write grant"),
        "{said}"
    );
    assert!(awaiting(&kernel).is_null());
    let asked = &questions(&kernel)[0];
    assert_eq!(asked["answer"]["by"], B);
    assert_eq!(asked["answer"]["grant"], "urn:cap:ledger:write:acme");
    let plain = source(&kernel, &at("item:1"), &[]);
    assert!(plain.contains(&format!("answered by {B} at ")), "{plain}");
    assert!(plain.contains(" under the write grant\n"), "{plain}");
}

/// An answer at an epoch that is not the claim's is refused as any note is.
#[test]
fn an_answer_at_another_epoch_is_refused() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let question = question_iris(&kernel).remove(0);
    conflict(
        answer(&kernel, &dispatcher(), "2", &question, "Wrong epoch"),
        "not epoch 2, so the note was not sent",
    );
    assert_eq!(awaiting(&kernel), "person");
}

/// ★ Rule 2: a question written as step 1 wrote it has no `asked` entry. It is answered, and
/// the feed gains only `answered`; nothing is back-filled.
#[test]
fn upgrade_a_question_asked_before_this_step_is_answered_without_backfill() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    // Step 1 wrote the same question with no entry in the feed: remove this one's, and move the
    // head back, so the store holds what step 1 left.
    let feed_iri = at("transition");
    raw_update(
        &kernel,
        &format!(
            "DELETE {{ GRAPH <{LIVE}> {{ ?entry ?p ?o . <{feed_iri}> <{NS}transitionHead> ?head }} }} \
             INSERT {{ GRAPH <{LIVE}> {{ <{feed_iri}> <{NS}transitionHead> ?was }} }} \
             WHERE {{ GRAPH <{LIVE}> {{ ?entry <{NS}transitionKind> \"asked\" ; ?p ?o . \
             <{feed_iri}> <{NS}transitionHead> ?head BIND(?head - 1 AS ?was) }} }}"
        ),
    );
    assert_eq!(feed_kinds(&kernel), ["filed", "claimed"]);
    assert_eq!(awaiting(&kernel), "person");
    let question = question_iris(&kernel).remove(0);
    answer(&kernel, &dispatcher(), "1", &question, "Yes").unwrap();
    assert!(awaiting(&kernel).is_null());
    assert_eq!(feed_kinds(&kernel), ["filed", "claimed", "answered"]);
    assert_eq!(feed(&kernel)[2]["seq"], 3);
    assert_eq!(questions(&kernel)[0]["state"], "answered");
}

/// Upgrade: a host at 0.28.1 or older drops `answers=` and writes an ordinary note. Read by
/// this version, that note answers nothing: the question still waits and can be answered.
#[test]
fn upgrade_a_note_without_answers_leaves_the_question_waiting() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let said = try_as(
        &kernel,
        &dispatcher(),
        Verb::Sink,
        &at("note"),
        &[("item", "1"), ("epoch", "1"), ("content", "Keep it")],
    )
    .unwrap();
    assert!(!said.contains("answering"), "{said}");
    assert_eq!(awaiting(&kernel), "person");
    assert_eq!(questions(&kernel)[0]["state"], "waiting");
    assert!(answers(&kernel).is_empty());
    assert!(!feed_kinds(&kernel).contains(&"answered".to_string()));
    let question = question_iris(&kernel).remove(0);
    answer(&kernel, &dispatcher(), "1", &question, "Keep it").unwrap();
    assert!(awaiting(&kernel).is_null());
}

// ------------------------------------------ the entry is in the same update as its change

/// Records every update the store is sent.
struct Recorder {
    store: Arc<dyn Space>,
    updates: Arc<Mutex<Vec<String>>>,
}

struct Recording {
    endpoint: Arc<dyn Endpoint>,
    updates: Arc<Mutex<Vec<String>>>,
}

impl Space for Recorder {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let updates = Arc::clone(&self.updates);
        self.store
            .resolve(request, scope)
            .map_endpoint(move |endpoint| {
                Arc::new(Recording { endpoint, updates }) as Arc<dyn Endpoint>
            })
    }
}

#[async_trait]
impl Endpoint for Recording {
    async fn invoke(&self, inv: &Invocation<'_>) -> ikigai_core::Result<Representation> {
        if inv.request.target.as_str() == "urn:iki:store:graph-update" {
            if let Ok(update) = inv.inline_str("content") {
                self.updates.lock().unwrap().push(update.to_string());
            }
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

/// ★ The question and its `asked` entry, and the answer, the cleared wait and its `answered`
/// entry, are each ONE update request, which the store applies as one transaction: there is
/// no moment where the change is visible without its entry. The feed holds `asked`, then
/// `answered`.
#[test]
fn each_entry_is_written_in_the_same_update_as_its_change() {
    let updates = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(Recorder {
            store,
            updates: Arc::clone(&updates),
        }) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    let kernel = with_item(
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default())),
    );
    claim(&kernel, &worker(A), &[("content", "worker-1")]).unwrap();
    updates.lock().unwrap().clear();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let asked: Vec<String> = std::mem::take(&mut *updates.lock().unwrap());
    let question = question_iris(&kernel).remove(0);
    let writes = |all: &[String], term: &str| -> Vec<String> {
        all.iter().filter(|u| u.contains(term)).cloned().collect()
    };
    let ask_writes = writes(&asked, &format!("<{NS}question> true"));
    assert_eq!(ask_writes.len(), 1, "{asked:#?}");
    for part in ["awaiting:person", "transitionHead", "\"asked\""] {
        assert!(
            ask_writes[0].contains(part),
            "{part} missing: {}",
            ask_writes[0]
        );
    }
    answer(&kernel, &dispatcher(), "1", &question, "Yes").unwrap();
    let answered: Vec<String> = std::mem::take(&mut *updates.lock().unwrap());
    let answer_writes = writes(&answered, &format!("<{NS}answers> <{question}>"));
    assert_eq!(answer_writes.len(), 1, "{answered:#?}");
    for part in ["awaiting:person", "transitionHead", "\"answered\""] {
        assert!(
            answer_writes[0].contains(part),
            "{part} missing: {}",
            answer_writes[0]
        );
    }
    assert_eq!(
        feed_kinds(&kernel),
        ["filed", "claimed", "asked", "answered"]
    );
}

// ------------------------------- step 2: the answer's own guards, between read and write

/// Ask, then answer with `between` landing after the answer's checks and before its update
/// (ledger #5262): the update's own guard refuses it. Returns the kernel and the refusal.
fn answer_with_a_change_between(between: fn(String) -> Between) -> (Arc<OnceLock<Kernel>>, Error) {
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
    ask(kernel, &worker(A), "1", "Keep the old column?").unwrap();
    let question = question_iris(kernel).remove(0);
    let between = between(question.clone());
    *armed.lock().unwrap() = Some(between.clone());
    let refused = answer(kernel, &dispatcher(), "1", &question, "Raced answer");
    assert!(armed.lock().unwrap().is_none(), "{between:?} never ran");
    let error = refused.expect_err(&format!("{between:?}: the answer landed"));
    let bodies: Vec<_> = item_json(kernel)["item"]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["text"].clone())
        .collect();
    assert!(
        !bodies.contains(&"Raced answer".into()),
        "{between:?}: {bodies:?}"
    );
    (cell, error)
}

fn refusal_text(error: &Error) -> String {
    match error {
        Error::Conflict(text) => text.clone(),
        other => panic!("expected a Conflict, got {other:?}"),
    }
}

#[test]
fn a_handback_between_the_read_and_the_answer_writes_nothing() {
    let (cell, error) = answer_with_a_change_between(|_| Between::Handback);
    let kernel = cell.get().unwrap();
    let text = refusal_text(&error);
    assert!(
        text.contains("was withdrawn and no longer waits for an answer"),
        "{text}"
    );
    assert!(text.contains("so nothing was written"), "{text}");
    assert!(answers(kernel).is_empty());
    assert!(!feed_kinds(kernel).contains(&"answered".to_string()));
    assert_eq!(awaiting(kernel), "dispatcher");
}

#[test]
fn a_release_between_the_read_and_the_answer_writes_nothing() {
    let (cell, error) = answer_with_a_change_between(|_| Between::Release);
    let kernel = cell.get().unwrap();
    let text = format!("{error:?}");
    assert!(text.contains("acme#1 is not claimed (its last claim was epoch 1), so the note was not sent. A note needs a current claim; an ordinary comment is still written"), "{text}");
    assert!(answers(kernel).is_empty());
    assert!(!feed_kinds(kernel).contains(&"answered".to_string()));
    assert_ne!(awaiting(kernel), "person");
}

#[test]
fn a_takeover_between_the_read_and_the_answer_writes_nothing() {
    let (cell, error) = answer_with_a_change_between(|_| Between::Takeover);
    let kernel = cell.get().unwrap();
    let text = format!("{error:?}");
    assert!(text.contains("acme#1 is held by worker-2 at epoch 2, not epoch 1, so the note was not sent. A note is addressed to the claim at exactly the epoch it names"), "{text}");
    assert!(answers(kernel).is_empty());
    assert!(!feed_kinds(kernel).contains(&"answered".to_string()));
    assert_eq!(holder(kernel), "worker-2");
    assert_ne!(awaiting(kernel), "person");
}

#[test]
fn a_close_between_the_read_and_the_answer_writes_nothing() {
    let (cell, error) = answer_with_a_change_between(|_| Between::Close);
    let kernel = cell.get().unwrap();
    let text = format!("{error:?}");
    assert!(text.contains("acme#1 is closed and held by nobody, so the note was not sent. A note needs a current claim; an ordinary comment is still written"), "{text}");
    assert!(answers(kernel).is_empty());
    assert!(!feed_kinds(kernel).contains(&"answered".to_string()));
    assert_ne!(awaiting(kernel), "person");
}

#[test]
fn another_answer_between_the_read_and_the_answer_writes_nothing() {
    let (cell, error) = answer_with_a_change_between(Between::Answer);
    let kernel = cell.get().unwrap();
    let text = refusal_text(&error);
    assert!(text.contains("was already answered by"), "{text}");
    assert!(
        text.contains("so nothing was written; the first answer stands"),
        "{text}"
    );
    let answered = answers(kernel);
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(answered[0]["text"], "The other answer");
    let kinds = feed_kinds(kernel);
    assert_eq!(
        kinds.iter().filter(|k| *k == "answered").count(),
        1,
        "{kinds:?}"
    );
    assert_ne!(awaiting(kernel), "person");
}

// ------------------------------------------- step 2: a key taken by another comment

fn keyed_answer(kernel: &Kernel, key: &str, question: &str, text: &str) -> Result<String, Error> {
    try_as(
        kernel,
        &dispatcher(),
        Verb::Sink,
        &at("note"),
        &[
            ("item", "1"),
            ("epoch", "1"),
            ("content", text),
            ("answers", question),
            ("key", key),
        ],
    )
}

#[test]
fn a_resent_answer_under_its_key_answers_existing() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Keep the old column?").unwrap();
    let question = question_iris(&kernel).remove(0);
    keyed_answer(&kernel, "k1", &question, "Yes").unwrap();
    let again = keyed_answer(&kernel, "k1", &question, "Yes").unwrap();
    assert!(
        again.contains("existing") || again.contains("Yes"),
        "{again}"
    );
    assert_eq!(answers(&kernel).len(), 1);
}

#[test]
fn a_key_held_by_an_ordinary_note_refuses_the_answer() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Keep the old column?").unwrap();
    let question = question_iris(&kernel).remove(0);
    try_as(
        &kernel,
        &dispatcher(),
        Verb::Sink,
        &at("note"),
        &[
            ("item", "1"),
            ("epoch", "1"),
            ("content", "Yes"),
            ("key", "k1"),
        ],
    )
    .unwrap();
    let text = refusal_text(&keyed_answer(&kernel, "k1", &question, "Yes").unwrap_err());
    assert!(
        text.starts_with("the key \"k1\" is already taken by the comment "),
        "{text}"
    );
    assert!(
        text.ends_with(&format!(
            ", which does not answer the question {question}, so nothing was written and the \
             question was not answered; send the answer under another key"
        )),
        "{text}"
    );
    assert!(answers(&kernel).is_empty());
    assert_eq!(awaiting(&kernel), "person");
}

#[test]
fn a_key_held_by_the_other_questions_answer_refuses_the_answer() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Keep the old column?").unwrap();
    ask(&kernel, &worker(A), "1", "And the index?").unwrap();
    let asked = question_iris(&kernel);
    keyed_answer(&kernel, "k1", &asked[0], "Yes").unwrap();
    let text = refusal_text(&keyed_answer(&kernel, "k1", &asked[1], "No").unwrap_err());
    assert!(text.contains("is already taken by the comment"), "{text}");
    assert!(
        text.contains(&format!("does not answer the question {}", asked[1])),
        "{text}"
    );
    assert_eq!(answers(&kernel).len(), 1);
    assert_eq!(awaiting(&kernel), "person");
}

// ------------------------------------------- step 2: an answer's cost is the item's own

/// The copy bound of a scoped update in these tests, and how many `itemRevision` quads other
/// items hold: past the bound on their own (ledger #5262, in the shape of
/// `tests/close_at_scale.rs`).
const BOUND: usize = 2_000;
const REVISIONS: usize = 2_500;

/// A ledger whose store copies at most [`BOUND`] quads into a scoped update, with
/// [`REVISIONS`] comments on other items, each with its `itemRevision`, written as data (which
/// the scoped door copies nothing for).
fn bounded_and_claimed() -> Kernel {
    let kernel = with_item(kernel_over(
        DurableStore::in_memory()
            .unwrap()
            .with_max_scoped_copy_quads(BOUND),
    ));
    let mut first = 0;
    while first < REVISIONS {
        let last = (first + 250).min(REVISIONS);
        let mut data = String::new();
        for k in first..last {
            let item = format!("urn:iki:ledger:{LEDGER}:item:filler{k:06}");
            data.push_str(&format!(
                "<{item}:comment:c> <{NS}onItem> <{item}> ; <{NS}itemRevision> {k} .\n"
            ));
        }
        sink(
            &kernel,
            "urn:iki:store:graph-update",
            &[
                ("graph", LIVE),
                (
                    "content",
                    &format!("INSERT DATA {{ GRAPH <{LIVE}> {{ {data} }} }}"),
                ),
            ],
        );
        first = last;
    }
    claim(
        &kernel,
        &worker(A),
        &[("content", "worker-1"), ("lease", "1s")],
    )
    .unwrap();
    kernel
}

#[test]
fn a_dispatchers_comment_and_answers_cost_the_items_own_at_scale() {
    let kernel = bounded_and_claimed();
    ask(&kernel, &worker(A), "1", "Keep the old column?").unwrap();
    ask(&kernel, &worker(A), "1", "And the index?").unwrap();
    let asked = question_iris(&kernel);
    comment(&kernel, &dispatcher(), &[("content", "Looking at it")]).unwrap();
    assert_eq!(awaiting(&kernel), "person");
    answer(&kernel, &dispatcher(), "1", &asked[1], "Keep the index").unwrap();
    assert_eq!(awaiting(&kernel), "person");
    answer(&kernel, &dispatcher(), "1", &asked[0], "Drop the column").unwrap();
    assert_ne!(awaiting(&kernel), "person");
    assert_eq!(answers(&kernel).len(), 2);
}

#[test]
fn a_dispatchers_comment_clears_a_handback_at_scale() {
    let kernel = bounded_and_claimed();
    comment(
        &kernel,
        &worker(A),
        &[("content", "Evidence"), ("handback", "true")],
    )
    .unwrap();
    assert_eq!(awaiting(&kernel), "dispatcher");
    comment(&kernel, &dispatcher(), &[("content", "Not yet")]).unwrap();
    assert_ne!(awaiting(&kernel), "dispatcher");
}

// ----------------------------------------- step 3 (ledger #5263): listed, never stalled

fn json_of(kernel: &Kernel, resource: &str, args: &[(&str, &str)]) -> serde_json::Value {
    let mut all = vec![("as", "application/json")];
    all.extend_from_slice(args);
    serde_json::from_str(&source(kernel, resource, &all)).expect("JSON")
}

fn listed(kernel: &Kernel, whom: &str) -> Vec<i64> {
    json_of(kernel, &at("items"), &[("awaiting", whom)])["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|row| row["number"].as_i64().expect("a number"))
        .collect()
}

fn doctor_checks(kernel: &Kernel, args: &[(&str, &str)]) -> Vec<String> {
    json_of(kernel, &at("doctor"), args)["problems"]
        .as_array()
        .expect("problems")
        .iter()
        .map(|p| p["check"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// `next`'s exclusion of item 1, as JSON.
fn excluded_one(kernel: &Kernel) -> serde_json::Value {
    json_of(kernel, &at("next"), &[])["excluded"]
        .as_array()
        .expect("excluded")
        .iter()
        .find(|e| e["item"]["number"] == 1)
        .cloned()
        .expect("item 1 is excluded")
}

/// Reads until the one-second lease of [`claimed`] has run out (a second per reading).
fn let_the_lease_expire(kernel: &Kernel) {
    for _ in 0..3 {
        source(kernel, &at("items"), &[]);
    }
}

/// ★ The item's "done when": with its lease expired, a question's item is listed by
/// `items awaiting=person`, excluded by `next` as `awaiting-person`, absent from `stalled`
/// and from the doctor's `lease-expired`, and in `question-stale` only past the threshold.
#[test]
fn a_question_is_listed_not_stalled() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Keep the old column?").unwrap();
    let_the_lease_expire(&kernel);
    assert!(item_json(&kernel)["item"]["claim"]["expires"]
        .as_str()
        .is_some());

    assert_eq!(listed(&kernel, "person"), [1]);
    assert!(listed(&kernel, "dispatcher").is_empty());

    let excluded = excluded_one(&kernel);
    assert_eq!(excluded["why"], "awaiting-person", "{excluded}");
    assert_eq!(excluded["holder"], "worker-1", "{excluded}");
    assert_eq!(
        excluded["reason"],
        "waiting on a person to answer a question from worker-1"
    );
    let plain = source(&kernel, &at("next"), &[]);
    assert!(
        plain.contains("acme#1 waiting on a person to answer a question from worker-1"),
        "{plain}"
    );

    let stalled = json_of(&kernel, &at("stalled"), &[]);
    assert_eq!(stalled["stalled"], serde_json::json!([]), "{stalled}");

    let checks = doctor_checks(&kernel, &[("question-age", "1h")]);
    assert!(!checks.contains(&"lease-expired".to_string()), "{checks:?}");
    assert!(
        !checks.contains(&"question-stale".to_string()),
        "{checks:?}"
    );
    let report = json_of(&kernel, &at("doctor"), &[("question-age", "1s")]);
    // (`orphaned` is this test's lifecycle: the item was never moved into flight.)
    let problems: Vec<_> = report["problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["check"] != "orphaned")
        .cloned()
        .collect();
    assert_eq!(problems.len(), 1, "{report}");
    assert_eq!(problems[0]["check"], "question-stale");
    let detail = problems[0]["detail"].as_str().unwrap();
    let question = question_iris(&kernel).remove(0);
    assert!(
        detail.starts_with(&format!(
            "acme#1's question {question} from worker-1 has waited for an answer for "
        )),
        "{detail}"
    );
    assert!(report["checks"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!("question-stale")));
    let plain = source(&kernel, &at("doctor"), &[("question-age", "1s")]);
    assert!(plain.contains("question-stale"), "{plain}");
    assert!(plain.contains("has waited for an answer for"), "{plain}");
}

/// A handed-back item is reported exactly as before: `awaiting-dispatcher` in `next`, no
/// holder, and the old sentence; and it is what `items awaiting=dispatcher` lists.
#[test]
fn a_handed_back_item_is_reported_as_before() {
    let kernel = claimed();
    comment(
        &kernel,
        &worker(A),
        &[("content", "Evidence: CI green"), ("handback", "true")],
    )
    .unwrap();
    let excluded = excluded_one(&kernel);
    assert_eq!(excluded["why"], "awaiting-dispatcher", "{excluded}");
    assert_eq!(excluded["reason"], "handed back, awaiting the dispatcher");
    assert!(excluded.get("holder").is_none_or(|h| h.is_null()));
    assert_eq!(listed(&kernel, "dispatcher"), [1]);
    assert!(listed(&kernel, "person").is_empty());
    assert_eq!(
        item_json(&kernel)["item"]["awaiting_at"]
            .as_str()
            .unwrap()
            .replace(".000Z", "Z"),
        awaiting_at(&kernel)
    );
}

/// `awaiting_at` is the stored `ledger:awaitingAt`, on the item and on its rows, and absent
/// from an item that waits for nobody.
#[test]
fn awaiting_at_is_the_stored_stamp_and_absent_without_a_wait() {
    let kernel = claimed();
    let item = item_json(&kernel)["item"].clone();
    assert!(item.get("awaiting_at").is_none(), "{item}");
    let raw = source(&kernel, &at("items"), &[("as", "application/json")]);
    assert!(!raw.contains("awaiting_at"), "{raw}");

    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let stored = awaiting_at(&kernel);
    let served = item_json(&kernel)["item"]["awaiting_at"]
        .as_str()
        .expect("awaiting_at")
        .replace(".000Z", "Z");
    assert_eq!(served, stored);
    let row = &json_of(&kernel, &at("items"), &[("awaiting", "person")])["items"][0];
    assert_eq!(
        row["awaiting_at"].as_str().unwrap().replace(".000Z", "Z"),
        stored
    );

    // Answered: the item waits for nobody again, and the field is gone.
    let question = question_iris(&kernel).remove(0);
    answer(&kernel, &dispatcher(), "1", &question, "This one.").unwrap();
    assert!(item_json(&kernel)["item"].get("awaiting_at").is_none());
}

/// A claimed item that is also blocked counts toward its blocker's `blocking`, on `items`
/// and on `next`, though `next` excludes it as claimed.
#[test]
fn a_claimed_blocked_item_counts_toward_blocking() {
    let kernel = claimed(); // #1, claimed by worker-1
    sink(&kernel, &at("append"), &[("content", "The blocker")]); // #2
    sink(&kernel, &at("append"), &[("content", "Closed one")]); // #3
    sink(
        &kernel,
        &at("link"),
        &[("item", "2"), ("content", "1"), ("type", "blocks")],
    );
    sink(
        &kernel,
        &at("link"),
        &[("item", "2"), ("content", "3"), ("type", "blocks")],
    );
    sink(&kernel, &at("close"), &[("item", "3")]);

    let rows = json_of(&kernel, &at("items"), &[("status", "all")]);
    let by_number = |n: i64| {
        rows["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["number"] == n)
            .cloned()
            .unwrap()
    };
    // Only the open blocked item counts; a row that blocks nothing has no field.
    assert_eq!(by_number(2)["blocking"], 1, "{rows}");
    assert!(by_number(1).get("blocking").is_none());

    let next = json_of(&kernel, &at("next"), &[]);
    let blocker = next["ranking"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["item"])
        .chain(
            next["excluded"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| &e["item"]),
        )
        .find(|i| i["number"] == 2)
        .cloned()
        .expect("#2 in next");
    assert_eq!(blocker["blocking"], 1, "{next}");
    // Excluded as claimed (or lease-expired, its lease being a second long), not blocked.
    assert_ne!(excluded_one(&kernel)["why"], "blocked");
}

/// A client written for 0.28 still reads the new JSON: it ignores the fields it does not
/// know, and a `why` it does not know is a string like any other.
#[test]
fn a_client_for_0_28_reads_the_new_json() {
    #[derive(serde::Deserialize)]
    struct Ref {
        number: i64,
        awaiting: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Exclusion {
        why: String,
        reason: String,
        item: Ref,
    }
    #[derive(serde::Deserialize)]
    struct Next {
        excluded: Vec<Exclusion>,
    }
    #[derive(serde::Deserialize)]
    struct Items {
        items: Vec<Ref>,
    }
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let next: Next =
        serde_json::from_str(&source(&kernel, &at("next"), &[("as", "application/json")]))
            .expect("a 0.28 client reads next");
    assert_eq!(next.excluded[0].item.number, 1);
    assert_eq!(next.excluded[0].item.awaiting.as_deref(), Some("person"));
    assert_eq!(next.excluded[0].why, "awaiting-person");
    assert!(!next.excluded[0].reason.is_empty());
    let items: Items = serde_json::from_str(&source(
        &kernel,
        &at("items"),
        &[("as", "application/json"), ("awaiting", "person")],
    ))
    .expect("a 0.28 client reads items");
    assert_eq!(items.items.len(), 1);
    // And this crate's own types read a row with the new fields, and one without them.
    let raw = source(&kernel, &at("item:1"), &[("as", "application/json")]);
    let doc: ikigai_ledger::json::ItemDocument = serde_json::from_str(&raw).unwrap();
    assert!(doc.item.awaiting_at.is_some());
    assert_eq!(doc.item.blocking, 0);
}

/// An unknown `awaiting=` is refused in one sentence naming the two values it takes.
#[test]
fn an_unknown_awaiting_value_is_refused() {
    let kernel = claimed();
    let result = try_as(
        &kernel,
        &dispatcher(),
        Verb::Source,
        &at("items"),
        &[("awaiting", "anyone")],
    );
    match result {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "awaiting");
            assert_eq!(
                detail,
                "`anyone` is not a party an item waits on: awaiting= takes person (a question \
                 waiting for an answer) or dispatcher (a hand-back waiting for a check)"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

// ------------------- step 4 (ledger #5301): one claim period to resume after an answer

/// ★ The grace after an answer (ledger #5301), each test on a clock the test moves. The
/// holder whose last waiting question is answered has one full claim period to resume, the
/// claim's own lease length counted from the answer: until then `next` says `claimed`, the
/// stalled view and the doctor's `lease-expired` leave it out and the sweep records nothing.
///
/// Replaces `an_answered_item_with_a_past_lease_is_stalled_as_any_claim_is`, which pinned the
/// opposite: stalled the moment it was answered, before its holder could resume.
mod grace {
    use std::sync::atomic::{AtomicU64, Ordering};

    use ikigai_core::{Clock, Iri, Time};
    use ikigai_ledger::SpaceConfig;

    use super::*;

    /// 2026-09-15T00:00:00Z.
    const T0: u64 = 1_789_430_400_000;
    const SECOND: u64 = 1_000;
    const MINUTE: u64 = 60 * SECOND;
    const HOUR: u64 = 60 * MINUTE;
    const ROUTE: &str = "needs-person";

    #[derive(Clone)]
    struct HandClock(Arc<AtomicU64>);

    impl HandClock {
        fn advance(&self, ms: u64) {
            self.0.fetch_add(ms, Ordering::SeqCst);
        }
    }

    impl Clock for HandClock {
        fn now(&self) -> Time {
            Time::from_millis(self.0.load(Ordering::SeqCst))
        }
    }

    /// A ledger with one item, claimed by worker-1 (as A) at epoch 1 with `lease` (none when
    /// `None`) at T0, on a host that labels a recorded lapse [`ROUTE`].
    fn claimed_on_hand(lease: Option<&str>) -> (Kernel, HandClock) {
        let clock = HandClock(Arc::new(AtomicU64::new(T0)));
        let space = Fallback::new(vec![
            Arc::new(ikigai_store::space(
                DurableStore::in_memory().expect("an in-memory store"),
            )) as Arc<dyn Space>,
            Arc::new(ikigai_ledger::space_with(
                SpaceConfig::default().lapse_label(LEDGER, ROUTE),
            )) as Arc<dyn Space>,
        ]);
        let kernel = with_item(
            Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
                .with_clock(Arc::new(clock.clone())),
        );
        let mut args = vec![("content", "worker-1")];
        if let Some(lease) = lease {
            args.push(("lease", lease));
        }
        claim(&kernel, &worker(A), &args).unwrap();
        assert_eq!(epoch(&kernel), Some(1));
        (kernel, clock)
    }

    /// worker-1 asks at epoch 1, the lease runs long past (two hours on a 30-minute lease),
    /// and a dispatcher answers: the grace runs to T0 + 2h30m.
    fn answered_long_after_the_lease() -> (Kernel, HandClock) {
        let (kernel, clock) = claimed_on_hand(Some("30m"));
        ask(&kernel, &worker(A), "1", "Keep the old column?").unwrap();
        clock.advance(2 * HOUR);
        assert_eq!(why(&kernel), "awaiting-person");
        let question = question_iris(&kernel).remove(0);
        answer(&kernel, &dispatcher(), "1", &question, "Drop it.").unwrap();
        assert!(awaiting(&kernel).is_null());
        (kernel, clock)
    }

    fn why(kernel: &Kernel) -> String {
        excluded_one(kernel)["why"].as_str().unwrap().to_string()
    }

    fn stalled_count(kernel: &Kernel) -> usize {
        json_of(kernel, &at("stalled"), &[])["stalled"]
            .as_array()
            .expect("stalled")
            .len()
    }

    fn lease_expired(kernel: &Kernel) -> bool {
        doctor_checks(kernel, &[]).contains(&"lease-expired".to_string())
    }

    fn sweep(kernel: &Kernel) -> String {
        sink(kernel, &at("lapse"), &[])
    }

    /// How many lapse events the ledger holds, straight from the store.
    fn lapse_events(kernel: &Kernel) -> usize {
        let rows: serde_json::Value = serde_json::from_str(&select(
            kernel,
            &format!("SELECT ?e WHERE {{ GRAPH <{LIVE}> {{ ?e a <{NS}LapseEvent> }} }}"),
        ))
        .expect("SPARQL JSON");
        rows["results"]["bindings"].as_array().unwrap().len()
    }

    fn labels(kernel: &Kernel) -> serde_json::Value {
        item_json(kernel)["item"]["labels"].clone()
    }

    /// Not stalled by any of the four, and a sweep records nothing and labels nothing.
    fn in_grace(kernel: &Kernel) {
        let excluded = excluded_one(kernel);
        assert_eq!(excluded["why"], "claimed", "{excluded}");
        assert_eq!(excluded["holder"], "worker-1", "{excluded}");
        // No new sentence: the one any running claim has.
        assert_eq!(excluded["reason"], "claimed by worker-1", "{excluded}");
        assert_eq!(stalled_count(kernel), 0);
        assert!(!lease_expired(kernel));
        let before = lapse_events(kernel);
        let swept = sweep(kernel);
        assert!(swept.contains("no lapse to record"), "{swept}");
        assert_eq!(lapse_events(kernel), before);
        assert!(
            !labels(kernel).to_string().contains(ROUTE),
            "{}",
            labels(kernel)
        );
    }

    /// Stalled by all four: `lease-expired`, listed, the doctor's problem, and a sweep records
    /// one lapse.
    fn stalled_now(kernel: &Kernel) {
        assert_eq!(why(kernel), "lease-expired");
        let reason = excluded_one(kernel)["reason"].as_str().unwrap().to_string();
        assert!(reason.starts_with("lease expired: claimed by "), "{reason}");
        assert_eq!(stalled_count(kernel), 1);
        assert!(lease_expired(kernel));
        let before = lapse_events(kernel);
        let swept = sweep(kernel);
        assert!(swept.contains("recorded 1 lapse(s)"), "{swept}");
        assert_eq!(lapse_events(kernel), before + 1);
    }

    /// ★ The item's "done when": answered with the lease long past, it is not stalled, not
    /// `lease-expired`, and a sweep records no lapse; one lease length after the answer it is
    /// stalled, `lease-expired`, and a sweep records one lapse. The item's JSON shows the
    /// lease's own end throughout: nothing stored changes.
    #[test]
    fn an_answered_item_has_one_claim_period_to_resume() {
        let (kernel, clock) = answered_long_after_the_lease();
        let expires = item_json(&kernel)["item"]["claim"]["expires"].clone();
        assert_eq!(expires, "2026-09-15T00:30:00.000Z");
        in_grace(&kernel);
        clock.advance(30 * MINUTE - SECOND);
        in_grace(&kernel);
        clock.advance(SECOND);
        stalled_now(&kernel);
        assert!(labels(&kernel).to_string().contains(ROUTE));
        // The lapse recorded is the lease's own, and a second sweep records nothing more.
        assert!(sweep(&kernel).contains("no new lapse"));
        assert_eq!(lapse_events(&kernel), 1);
        assert_eq!(item_json(&kernel)["item"]["claim"]["expires"], expires);
    }

    /// The grace is the claim's lease length after the answer, counted from the answer, not
    /// from the lease: a lease renewed to end after the grace is not shortened.
    #[test]
    fn a_lease_that_ends_after_the_grace_is_not_shortened() {
        let (kernel, clock) = claimed_on_hand(Some("30m"));
        ask(&kernel, &worker(A), "1", "Which?").unwrap();
        clock.advance(5 * MINUTE);
        let question = question_iris(&kernel).remove(0);
        answer(&kernel, &dispatcher(), "1", &question, "This one.").unwrap();
        clock.advance(5 * MINUTE);
        // The holder resumes at T0 + 10m on a two-hour lease: the lease ends at T0 + 2h10m,
        // after the grace (the answer at T0 + 5m plus two hours).
        renew(&kernel, "2h").unwrap();
        clock.advance(2 * HOUR - 4 * MINUTE); // T0 + 2h6m: past the grace, inside the lease
        in_grace(&kernel);
        clock.advance(4 * MINUTE); // T0 + 2h10m: the lease's end
        stalled_now(&kernel);
    }

    fn renew(kernel: &Kernel, lease: &str) -> Result<String, Error> {
        claim(
            kernel,
            &worker(A),
            &[
                ("content", "worker-1"),
                ("renew", "true"),
                ("epoch", "1"),
                ("lease", lease),
            ],
        )
    }

    /// A renewal during the grace is accepted as it is today, and the claim then runs on its
    /// new lease, or the grace if that ends later.
    #[test]
    fn a_renewal_during_the_grace_is_accepted_and_runs_on() {
        let (kernel, clock) = answered_long_after_the_lease();
        clock.advance(10 * MINUTE);
        renew(&kernel, "30m").unwrap(); // the lease now ends at T0 + 2h40m
        assert_eq!(
            item_json(&kernel)["item"]["claim"]["expires"],
            "2026-09-15T02:40:00.000Z"
        );
        clock.advance(25 * MINUTE); // T0 + 2h35m: past the grace, inside the new lease
        in_grace(&kernel);
        clock.advance(5 * MINUTE);
        stalled_now(&kernel);
    }

    /// Two questions answered at different times: the wait ends with the last answer, and the
    /// grace counts from it.
    #[test]
    fn with_two_questions_the_last_answer_counts() {
        let (kernel, clock) = claimed_on_hand(Some("30m"));
        ask(&kernel, &worker(A), "1", "Keep the old column?").unwrap();
        ask(&kernel, &worker(A), "1", "And the index?").unwrap();
        let asked = question_iris(&kernel);
        clock.advance(2 * HOUR);
        answer(&kernel, &dispatcher(), "1", &asked[0], "Drop it.").unwrap();
        assert_eq!(awaiting(&kernel), "person");
        clock.advance(20 * MINUTE);
        answer(&kernel, &dispatcher(), "1", &asked[1], "Keep it.").unwrap();
        assert!(awaiting(&kernel).is_null());
        clock.advance(25 * MINUTE); // past the first answer's grace, inside the last's
        in_grace(&kernel);
        clock.advance(5 * MINUTE); // T0 + 2h50m: the last answer's grace ends
        stalled_now(&kernel);
    }

    /// An ordinary comment during the grace, the holder's or a dispatcher's, does not extend
    /// it, though a dispatcher's writes `ledger:awaitingAt`.
    #[test]
    fn an_ordinary_comment_does_not_extend_the_grace() {
        let (kernel, clock) = answered_long_after_the_lease();
        clock.advance(10 * MINUTE);
        comment(&kernel, &worker(A), &[("content", "Thanks, resuming")]).unwrap();
        clock.advance(10 * MINUTE);
        comment(&kernel, &dispatcher(), &[("content", "Go ahead")]).unwrap();
        clock.advance(9 * MINUTE);
        in_grace(&kernel);
        clock.advance(MINUTE); // T0 + 2h30m: the answer's grace ends, comments or not
        stalled_now(&kernel);
    }

    /// A takeover during the grace still works (the lease has run out), and the new claim,
    /// at a new epoch, gets no grace from the old claim's answer. A plain claim by another is
    /// refused during the grace, as it is today.
    #[test]
    fn a_takeover_during_the_grace_works_and_inherits_no_grace() {
        let (kernel, clock) = answered_long_after_the_lease();
        clock.advance(5 * MINUTE);
        assert!(claim(&kernel, &worker(B), &[("content", "worker-2")]).is_err());
        claim(
            &kernel,
            &worker(B),
            &[
                ("content", "worker-2"),
                ("takeover", "true"),
                ("from", "worker-1"),
                ("lease", "1m"),
            ],
        )
        .unwrap();
        assert_eq!(epoch(&kernel), Some(2));
        assert_eq!(holder(&kernel), "worker-2");
        assert_eq!(why(&kernel), "claimed");
        clock.advance(MINUTE); // the new lease ends; the old answer's grace would run 24m more
        stalled_now(&kernel);
    }

    /// A claim with no lease never runs out, answered or not.
    #[test]
    fn a_claim_with_no_lease_never_runs_out() {
        let (kernel, clock) = claimed_on_hand(None);
        ask(&kernel, &worker(A), "1", "Which?").unwrap();
        let question = question_iris(&kernel).remove(0);
        answer(&kernel, &dispatcher(), "1", &question, "This one.").unwrap();
        clock.advance(400 * 24 * HOUR);
        in_grace(&kernel);
    }

    /// A withdrawn question has no answer and gives no grace: a hand-back the dispatcher
    /// rejects leaves the claim on its run-out lease, stalled at once.
    #[test]
    fn a_withdrawn_question_gives_no_grace() {
        let (kernel, clock) = claimed_on_hand(Some("30m"));
        ask(&kernel, &worker(A), "1", "Which?").unwrap();
        comment(
            &kernel,
            &worker(A),
            &[("content", "Giving up"), ("handback", "true")],
        )
        .unwrap();
        clock.advance(2 * HOUR);
        comment(
            &kernel,
            &dispatcher(),
            &[("content", "Not yet"), ("rejects", "true")],
        )
        .unwrap();
        assert!(awaiting(&kernel).is_null());
        assert_eq!(questions(&kernel)[0]["state"], "withdrawn");
        stalled_now(&kernel);
    }

    /// A question whose wait ended with no answer (an older host's dispatcher comment) gives
    /// no grace either.
    #[test]
    fn a_wait_that_ended_with_no_answer_gives_no_grace() {
        let (kernel, clock) = claimed_on_hand(Some("30m"));
        ask(&kernel, &worker(A), "1", "Which?").unwrap();
        let item = item_iri(&kernel);
        raw_update(
            &kernel,
            &format!("DELETE WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}awaiting> ?o }} }}"),
        );
        assert_eq!(questions(&kernel)[0]["state"], "ended");
        clock.advance(2 * HOUR);
        stalled_now(&kernel);
    }

    /// The sweep's write holds the grace it read without the grace's own pattern, whose
    /// answers and times are not anchored on the item: under a copy bound the other items'
    /// revisions already exceed, a sweep after an answered question still records its lapse.
    #[test]
    fn a_sweep_after_an_answer_costs_the_items_own_at_scale() {
        let kernel = bounded_and_claimed(); // a one-second lease, a second per reading
        ask(&kernel, &worker(A), "1", "Which?").unwrap();
        let question = question_iris(&kernel).remove(0);
        answer(&kernel, &dispatcher(), "1", &question, "This one.").unwrap();
        let_the_lease_expire(&kernel); // and the one-second grace with it
        let swept = sweep(&kernel);
        assert!(swept.contains("recorded 1 lapse(s)"), "{swept}");
        assert_eq!(lapse_events(&kernel), 1);
    }

    fn cached(kernel: &Kernel, resource: &str) -> bool {
        let request = Request::new(Verb::Source, Iri::parse(at(resource)).unwrap());
        kernel.is_cached(&request, &Capability::root())
    }

    /// A cached `next`, stalled view and doctor answer turns over when the grace ends, with
    /// nothing written, as it does when a lease ends.
    #[test]
    fn cached_answers_turn_over_when_the_grace_ends() {
        let (kernel, clock) = answered_long_after_the_lease();
        let read = |kernel: &Kernel| {
            for resource in ["next", "stalled", "doctor"] {
                source(kernel, &at(resource), &[]);
            }
        };
        read(&kernel);
        for resource in ["next", "stalled", "doctor"] {
            assert!(cached(&kernel, resource), "{resource} is not cached");
        }
        clock.advance(29 * MINUTE);
        for resource in ["next", "stalled", "doctor"] {
            assert!(cached(&kernel, resource), "{resource} turned over early");
        }
        clock.advance(MINUTE);
        for resource in ["next", "stalled", "doctor"] {
            assert!(
                !cached(&kernel, resource),
                "a cached {resource} outlived the grace"
            );
        }
        assert!(source(&kernel, &at("next"), &[]).contains("lease expired"));
        assert!(source(&kernel, &at("stalled"), &[]).contains("1 stalled item(s)"));
        assert!(source(&kernel, &at("doctor"), &[]).contains("lease-expired"));
    }
}

/// ★ Upgrade: a host at 0.28.1 or older cleared a waiting question's wait on any dispatcher
/// comment, leaving an unanswered question, the claim and its epoch, and no `awaiting`. The
/// question is said to have ended with no answer: never answered, never withdrawn.
#[test]
fn upgrade_a_wait_an_older_host_ended_says_only_what_the_ledger_proves() {
    let kernel = claimed();
    ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let item = item_iri(&kernel);
    // What a 0.28.1 dispatcher comment leaves: the comment, and `awaiting` gone.
    raw_update(
        &kernel,
        &format!("DELETE WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}awaiting> ?o }} }}"),
    );
    assert!(awaiting(&kernel).is_null());
    let q = &questions(&kernel)[0];
    assert_eq!(q["state"], "ended", "{q}");
    let detail = source(&kernel, &at("item:1"), &[]);
    assert!(
        detail.contains(
            "question from worker-1 at epoch 1, no longer waiting: the wait ended with no \
             answer, and nothing on the ledger says what ended it"
        ),
        "{detail}"
    );
    assert!(!detail.contains("withdrawn"), "{detail}");
    assert!(!detail.contains("answered by"), "{detail}");
    // Not listed as waiting, and an answer to it is refused, writing nothing.
    assert!(listed(&kernel, "person").is_empty());
    let question = question_iris(&kernel).remove(0);
    let before = comment_count(&kernel);
    conflict(
        answer(&kernel, &dispatcher(), "1", &question, "Late."),
        "its wait ended with no answer, and nothing on the ledger says what ended it",
    );
    assert_eq!(comment_count(&kernel), before);
}

// ------------------------------------------------- step 6: choices (ledger #5266)

fn turtle_choices(turtle: &str) -> Vec<String> {
    oxrdfio::RdfParser::from_format(oxrdfio::RdfFormat::Turtle)
        .for_reader(turtle.as_bytes())
        .map(|quad| quad.expect("valid Turtle"))
        .filter(|quad| quad.predicate.as_str() == ikigai_ledger::vocabulary::QUESTION_CHOICE)
        .map(|quad| match quad.object {
            oxrdf::Term::Literal(value) => value.value().to_string(),
            other => panic!("expected a list of choices in one literal, got {other}"),
        })
        .collect()
}

fn invalid_choice(result: Result<String, Error>, expected: &str) {
    match result {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "choice");
            assert_eq!(detail, expected);
        }
        other => panic!("expected an invalid choice, got {other:?}"),
    }
}

fn pick(kernel: &Kernel, question: &str, number: &str) -> Result<String, Error> {
    try_as(
        kernel,
        &dispatcher(),
        Verb::Sink,
        &at("note"),
        &[
            ("item", "1"),
            ("epoch", "1"),
            ("answers", question),
            ("choice", number),
        ],
    )
}

fn sink_contract(resource: &str) -> ikigai_core::ActionSpec {
    let space = ikigai_ledger::space();
    let request = Request::new(Verb::Meta, Iri::parse(at(resource)).unwrap());
    let Resolution::Hit(resolved) = space.resolve(&request, &Scope::empty()) else {
        panic!("{resource} did not resolve");
    };
    resolved
        .endpoint
        .describe()
        .action_specs()
        .into_iter()
        .find(|a| a.verb == Verb::Sink)
        .unwrap()
}

#[test]
fn a_choice_is_one_answer() {
    let kernel = claimed();
    let choices = ["rename it", "keep the column", "drop it"];
    // Use the same contract as adapters. The kernel takes one value per name.
    let joined = sink_contract("comment")
        .join_repeats(&ikigai_core::ProposedArgs::parse(
            "choice=rename it&choice=keep the column&choice=drop it",
        ))
        .unwrap();
    let receipt = comment(
        &kernel,
        &worker(A),
        &[
            ("content", "Which?"),
            ("asks", "true"),
            ("epoch", "1"),
            ("choice", joined.get("choice").unwrap()),
        ],
    )
    .unwrap();
    let lines = [
        "choice 1: rename it",
        "choice 2: keep the column",
        "choice 3: drop it",
    ];
    let block = format!("    {}\n", lines.join("\n    "));
    assert!(receipt.ends_with(&block), "{receipt}");
    for (resource, args) in [("item:1", vec![]), ("comment", vec![("item", "1")])] {
        let plain = source(&kernel, &at(resource), &args);
        assert!(plain.contains(&format!("    Which?\n{block}")), "{plain}");
        let mut turtle_args = args;
        turtle_args.push(("as", "text/turtle"));
        assert_eq!(
            turtle_choices(&source(&kernel, &at(resource), &turtle_args)),
            [choices.join("\n")]
        );
    }
    let page = json_of(&kernel, &at("comment"), &[("item", "1")]);
    let listing = json_of(&kernel, &at("items"), &[("comments", "last")]);
    let all = json_of(&kernel, &at("items"), &[]);
    for question in [
        &questions(&kernel)[0],
        &page["comments"][0],
        &listing["items"][0]["comments"][0],
        &all["items"][0]["comments"][0],
    ] {
        assert_eq!(question["choices"], serde_json::json!(choices));
        assert_eq!(question["choice_lines"], serde_json::json!(lines));
    }

    let q = &question_iris(&kernel)[0];
    let before = item_json(&kernel);
    for number in ["4", "0", "-1", "two", "", "18446744073709551616"] {
        invalid_choice(
            pick(&kernel, q, number),
            "this question takes a choice number from 1 to 3, so nothing was written",
        );
    }
    assert_eq!(item_json(&kernel), before);
    assert_eq!(feed_kinds(&kernel), ["filed", "claimed", "asked"]);
    pick(&kernel, q, "2").unwrap();
    assert_eq!(answers(&kernel)[0]["text"], choices[1]);
    assert_eq!(answers(&kernel)[0]["answers"], *q);
    assert_eq!(questions(&kernel)[0]["choices"], serde_json::json!(choices));
    assert!(awaiting(&kernel).is_null());
    conflict(pick(&kernel, q, "1"), "already answered");
    assert_eq!(answers(&kernel).len(), 1);
    assert_eq!(
        feed_kinds(&kernel),
        ["filed", "claimed", "asked", "answered"]
    );
    let notes = try_as(
        &kernel,
        &worker(A),
        Verb::Source,
        &at("item:1:notes"),
        &[("epoch", "1")],
    )
    .unwrap();
    assert!(notes.contains("    keep the column\n"), "{notes}");
}

fn offer(kernel: &Kernel, choices: &str) -> Result<String, Error> {
    comment(
        kernel,
        &worker(A),
        &[
            ("content", "Which?"),
            ("asks", "true"),
            ("epoch", "1"),
            ("choice", choices),
            ("as", "application/json"),
        ],
    )
}

#[test]
fn invalid_choices_write_nothing() {
    let kernel = claimed();
    let before = item_json(&kernel);
    invalid_choice(
        offer(&kernel, "1\n2\n3\n4\n5\n6"),
        "a question takes at most 5 choices, so nothing was written",
    );
    for empty in ["", " ", "a\n", "a\n \nb", "\nb"] {
        invalid_choice(
            offer(&kernel, empty),
            "each choice needs some text, so nothing was written",
        );
    }
    invalid_choice(
        offer(&kernel, &"é".repeat(81)),
        "each choice takes at most 80 characters, so nothing was written",
    );
    invalid_choice(
        comment(
            &kernel,
            &worker(A),
            &[("content", "Which?"), ("choice", "one")],
        ),
        "a comment needs `asks=true` to offer choices, so nothing was written",
    );
    invalid_choice(
        try_as(
            &kernel,
            &dispatcher(),
            Verb::Sink,
            &at("note"),
            &[("item", "1"), ("epoch", "1"), ("choice", "1")],
        ),
        "a choice needs the question IRI in `answers=`, so nothing was written",
    );
    assert_eq!(item_json(&kernel), before);
    assert_eq!(feed_kinds(&kernel), ["filed", "claimed"]);
}

#[test]
fn choices_are_data_on_every_face() {
    let kernel = claimed();
    let text = "keep \"it\", \\ <urn:x>\t\u{1b}[31m\u{202e}end";
    let long = "é".repeat(80);
    let choices = [text, "same", "same", "four", &long];
    let receipt: serde_json::Value =
        serde_json::from_str(&offer(&kernel, &choices.join("\n")).unwrap()).unwrap();
    let question = &questions(&kernel)[0];
    let line = r#"choice 1: keep "it", \ <urn:x>\t\u{1b}[31m\u{202e}end"#;
    for q in [question, &receipt["comment"]] {
        assert_eq!(q["choices"], serde_json::json!(choices));
        assert_eq!(q["choice_lines"][0], line);
    }
    let plain = source(&kernel, &at("item:1"), &[]);
    assert!(plain.contains(&format!("    {line}\n")), "{plain:?}");
    assert!(!plain.contains(['\u{1b}', '\u{202e}']));
    let turtle = source(&kernel, &at("item:1"), &[("as", "text/turtle")]);
    assert_eq!(turtle_choices(&turtle), [choices.join("\n")]);
    pick(&kernel, question["id"].as_str().unwrap(), "5").unwrap();
    assert_eq!(answers(&kernel)[0]["text"], long);
}

#[test]
fn a_question_without_choices_keeps_its_faces() {
    let kernel = claimed();
    let receipt = ask(&kernel, &worker(A), "1", "Which?").unwrap();
    let q = &question_iris(&kernel)[0];
    assert_eq!(
        receipt,
        format!("asked a question on acme#1 ({q}) awaiting-person\n")
    );
    let plain = source(&kernel, &at("item:1"), &[]);
    assert!(
        plain.ends_with(
            "    question from worker-1 at epoch 1, waiting for an answer\n    Which?\n"
        ),
        "{plain}"
    );
    let question = &questions(&kernel)[0];
    assert!(question.get("choices").is_none());
    assert!(question.get("choice_lines").is_none());
    assert!(turtle_choices(&source(&kernel, &at("item:1"), &[("as", "text/turtle")])).is_empty());
    invalid_choice(
        pick(&kernel, q, "1"),
        "this question takes only a text answer, so nothing was written",
    );
    answer(&kernel, &dispatcher(), "1", q, "Neither").unwrap();
    assert_eq!(answers(&kernel)[0]["text"], "Neither");
}

#[test]
fn upgrade_a_text_client_can_answer_a_question_with_choices() {
    let kernel = claimed();
    offer(&kernel, "keep it").unwrap();
    let q = &question_iris(&kernel)[0];
    // A question-aware client that predates choices reads the fields it knows.
    #[derive(serde::Deserialize)]
    struct OldQuestion {
        id: String,
        kind: String,
        state: String,
        text: String,
        epoch: u64,
    }
    let old: OldQuestion = serde_json::from_value(questions(&kernel).remove(0)).unwrap();
    assert_eq!(old.id, *q);
    assert_eq!(old.kind, "question");
    assert_eq!(old.state, "waiting");
    assert_eq!(old.text, "Which?");
    invalid_choice(
        pick(&kernel, q, "2"),
        "this question offers only choice 1, so nothing was written",
    );
    answer(
        &kernel,
        &dispatcher(),
        &old.epoch.to_string(),
        &old.id,
        "Ask again tomorrow",
    )
    .unwrap();
    assert_eq!(answers(&kernel)[0]["text"], "Ask again tomorrow");

    offer(&kernel, "keep it\ndrop it").unwrap();
    let second = &question_iris(&kernel)[1];
    try_as(
        &kernel,
        &dispatcher(),
        Verb::Sink,
        &at("note"),
        &[
            ("item", "1"),
            ("epoch", "1"),
            ("answers", second),
            ("choice", "1"),
            ("content", "Keep it until June"),
        ],
    )
    .unwrap();
    assert_eq!(answers(&kernel)[1]["text"], "Keep it until June");
}

#[test]
fn a_choice_survives_a_keyed_retry() {
    let kernel = claimed();
    let args = [
        ("content", "Which?"),
        ("asks", "true"),
        ("epoch", "1"),
        ("choice", "keep\ndrop"),
        ("key", "ask"),
        ("as", "application/json"),
    ];
    let send = || -> serde_json::Value {
        serde_json::from_str(&comment(&kernel, &worker(A), &args).unwrap()).unwrap()
    };
    let asked = send();
    let again = send();
    assert_eq!(asked["comment"], again["comment"]);
    assert_eq!(
        again["comment"]["choices"],
        serde_json::json!(["keep", "drop"])
    );
    let question = asked["comment"]["id"].as_str().unwrap();
    let note = [
        ("item", "1"),
        ("epoch", "1"),
        ("choice", "1"),
        ("answers", question),
        ("key", "answer"),
        ("as", "application/json"),
    ];
    let contract = sink_contract("note");
    assert!(contract
        .check(&ikigai_core::ProposedArgs::from_pairs(note))
        .is_empty());
    assert!(!contract
        .check(&ikigai_core::ProposedArgs::parse("item=1&epoch=1"))
        .is_empty());
    for _ in 0..2 {
        let receipt = try_as(&kernel, &dispatcher(), Verb::Sink, &at("note"), &note).unwrap();
        let body: serde_json::Value = serde_json::from_str(&receipt).unwrap();
        assert_eq!(body["comment"]["text"], "keep");
    }
    assert_eq!(
        feed_kinds(&kernel),
        ["filed", "claimed", "asked", "answered"]
    );
}

/// The engine's `sink … choice=2` with nothing after it sends `content=""` beside the number.
#[test]
fn a_pick_with_blank_text_takes_the_choices_words() {
    let kernel = claimed();
    for (i, blank) in ["", " \n"].into_iter().enumerate() {
        offer(&kernel, "keep it\ndrop it").unwrap();
        let q = &question_iris(&kernel)[i];
        try_as(
            &kernel,
            &dispatcher(),
            Verb::Sink,
            &at("note"),
            &[
                ("item", "1"),
                ("epoch", "1"),
                ("answers", q),
                ("choice", "2"),
                ("content", blank),
            ],
        )
        .unwrap();
        assert_eq!(answers(&kernel)[i]["text"], "drop it");
    }
}
