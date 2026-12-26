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

use std::sync::Arc;

use common::*;
use ikigai_core::{Capability, Error, Fallback, Kernel, Space, Verb};
use ikigai_store::DurableStore;

const LEDGER: &str = "acme";
const A: &str = "urn:iki:gonk:client:aaaa";
const B: &str = "urn:iki:gonk:client:bbbb";
const D: &str = "urn:iki:gonk:passkey:dispatcher";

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
    conflict(
        ask(&kernel, &worker(A), "1", "Third?"),
        "has already asked 2 questions at epoch 1, the most a claim may ask (2); hand the item back instead",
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
        Err(Error::Denied(why)) => assert!(
            why.to_string()
                .contains("a question is asked by the claim's holder"),
            "{why}"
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
        Err(Error::InvalidArgument { name, .. }) => assert_eq!(name, "epoch"),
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
    conflict(
        ask(&kernel, &worker(A), "1", "And?"),
        "#1 is handed back, awaiting the dispatcher; a question needs a claim that is still working",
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
        answer.contains("the question is still waiting: answer it with a note"),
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
