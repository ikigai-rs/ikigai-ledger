//! **A close can be refused when somebody has claimed the item since it was read** (ledger
//! #5487). `if_claim_digest` names the claim the closer saw; the update's first operation
//! decides, so a claim landing between the read and the write leaves nothing written.

use super::*;
use ikigai_core::Error;

const ITEM: &str = "urn:iki:ledger:item:1";
const CLOSE: &str = "urn:iki:ledger:close";
const CLAIM: &str = "urn:iki:ledger:claim";

fn read(k: &Kernel) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(&source(k, ITEM, &[("as", "application/json")]))
        .unwrap()["item"]
        .clone()
}

fn claim_digest(k: &Kernel) -> String {
    read(k)["claim_digest"].as_str().unwrap().to_string()
}

fn close(k: &Kernel, args: &[(&str, &str)]) -> Result<String> {
    let mut all = vec![("item", "#1")];
    all.extend_from_slice(args);
    try_verb(k, Verb::Sink, CLOSE, &all)
}

fn refused(result: Result<String>) -> String {
    match result {
        Err(Error::Conflict(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// Nothing written: still open, no close event, no release record, and the claim kept.
fn nothing_written(k: &Kernel, item: &str, holder: Option<&str>) {
    assert_eq!(read(k)["status"], "open");
    assert!(close_events(k, item).is_empty());
    assert!(releases(k, item).is_empty());
    assert_eq!(
        holders(k, item),
        holder.map(|h| vec![h.to_string()]).unwrap_or_default()
    );
}

#[test]
fn a_claim_made_between_the_read_and_the_close_refuses_it() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    let before = read(k);
    let seen = before["claim_digest"].as_str().unwrap().to_string();
    sink(k, CLAIM, &[("item", "#1"), ("content", "other")]);
    let after = read(k);
    assert_eq!(
        after["digest"], before["digest"],
        "the digest cannot see it"
    );
    assert_ne!(after["claim_digest"], before["claim_digest"]);
    // The fault: a close with the digest alone still releases the other caller's claim.
    let message = refused(close(k, &[("if_claim_digest", &seen)]));
    assert!(
        message.contains("is now held by other")
            && message.contains("nothing was written")
            && message.contains(&seen),
        "{message}"
    );
    nothing_written(k, &item, Some("other"));
}

#[test]
fn a_claim_landing_after_the_closes_own_read_refuses_it_in_the_update() {
    let (cell, schedule) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    let seen = claim_digest(k);
    *schedule.armed.lock().unwrap() = Some(request(
        Verb::Sink,
        CLAIM,
        &[("item", "#1"), ("content", "late-worker")],
    ));
    let message = refused(close(k, &[("if_claim_digest", &seen)]));
    assert!(
        schedule.armed.lock().unwrap().is_none(),
        "the claim never ran"
    );
    assert!(message.contains("is now held by late-worker"), "{message}");
    nothing_written(k, &item, Some("late-worker"));
    assert!(comments(k, &item).is_empty());
}

#[test]
fn a_hand_back_in_between_refuses() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    sink(k, CLAIM, &[("item", "#1"), ("content", "worker-1")]);
    let seen = claim_digest(k);
    sink(
        k,
        "urn:iki:ledger:comment",
        &[("item", "#1"), ("content", "done"), ("handback", "true")],
    );
    let message = refused(close(k, &[("if_claim_digest", &seen)]));
    assert!(
        message.contains("handed back and awaits its dispatcher"),
        "{message}"
    );
    assert_eq!(read(k)["status"], "open");
    assert!(close_events(k, &item).is_empty());
}

#[test]
fn a_renewal_by_the_same_holder_is_accepted() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    sink(
        k,
        CLAIM,
        &[("item", "#1"), ("content", "worker-1"), ("lease", "1h")],
    );
    let seen = claim_digest(k);
    sink(
        k,
        CLAIM,
        &[
            ("item", "#1"),
            ("content", "worker-1"),
            ("renew", "true"),
            ("lease", "2h"),
        ],
    );
    assert_eq!(claim_digest(k), seen, "the lease's end is not covered");
    close(k, &[("if_claim_digest", &seen)]).unwrap();
    assert_eq!(read(k)["status"], "closed");
    assert_eq!(close_events(k, &item).len(), 1);
}

#[test]
fn a_release_and_a_new_claim_by_the_same_holder_refuses() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    sink(k, CLAIM, &[("item", "#1"), ("content", "worker-1")]);
    let seen = claim_digest(k);
    delete(k, CLAIM, &[("item", "#1")]);
    sink(k, CLAIM, &[("item", "#1"), ("content", "worker-1")]);
    let message = refused(close(k, &[("if_claim_digest", &seen)]));
    assert!(message.contains("at epoch 2"), "{message}");
    nothing_written(k, &item, Some("worker-1"));
}

#[test]
fn a_release_in_between_says_nobody_holds_it() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    sink(k, CLAIM, &[("item", "#1"), ("content", "worker-1")]);
    let seen = claim_digest(k);
    delete(k, CLAIM, &[("item", "#1")]);
    let message = refused(close(k, &[("if_claim_digest", &seen)]));
    assert!(message.contains("nobody holds #1 any more"), "{message}");
    nothing_written(k, &item, None);
}

#[test]
fn a_claim_from_before_epochs_and_principals_is_stable_and_a_new_claim_moves_it() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    sink(
        k,
        "urn:iki:store:graph-update",
        &[
            ("graph", LIVE),
            (
                "content",
                &format!(
                    "INSERT DATA {{ GRAPH <{LIVE}> {{ <{item}> <{NS}claimedBy> \"old-worker\" }} }}"
                ),
            ),
        ],
    );
    let seen = claim_digest(k);
    assert_eq!(
        seen,
        ikigai_ledger::model::claim_digest_of(&[Some("old-worker"), None, None, None])
    );
    assert_eq!(claim_digest(k), seen, "stable across reads");
    delete(k, CLAIM, &[("item", "#1")]);
    sink(k, CLAIM, &[("item", "#1"), ("content", "old-worker")]);
    assert_ne!(claim_digest(k), seen);
    refused(close(k, &[("if_claim_digest", &seen)]));
}

#[test]
fn with_if_digest_each_wrong_alone_refuses_and_is_named() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    let digest = read(k)["digest"].as_str().unwrap().to_string();
    let claim = claim_digest(k);
    let wrong = format!("sha256:{}", "0".repeat(64));
    let message = refused(close(
        k,
        &[("if_digest", &wrong), ("if_claim_digest", &claim)],
    ));
    assert!(
        message.contains("expected digest") && !message.contains("claim digest"),
        "{message}"
    );
    let message = refused(close(
        k,
        &[("if_digest", &digest), ("if_claim_digest", &wrong)],
    ));
    assert!(
        message.contains("expected claim digest") && !message.contains("expected digest"),
        "{message}"
    );
    nothing_written(k, &item, None);
    // And with `epoch` too: the claim the closer holds, by its digest and its epoch.
    sink(k, CLAIM, &[("item", "#1"), ("content", "worker-1")]);
    let claim = claim_digest(k);
    close(
        k,
        &[
            ("if_digest", &digest),
            ("if_claim_digest", &claim),
            ("epoch", "1"),
        ],
    )
    .unwrap();
    assert_eq!(close_events(k, &item).len(), 1);
}

#[test]
fn an_idempotency_key_answers_the_first_answer_and_a_refusal_never_closes() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    let seen = claim_digest(k);
    let args = [
        ("if_claim_digest", seen.as_str()),
        ("idempotency-key", "k-1"),
    ];
    let first = close(k, &args).unwrap();
    assert_eq!(close(k, &args).unwrap(), first);
    assert_eq!(close_events(k, &item).len(), 1);

    let other = append_iri(k, "second", &[]);
    let read2 = serde_json::from_str::<serde_json::Value>(&source(
        k,
        "urn:iki:ledger:item:2",
        &[("as", "application/json")],
    ))
    .unwrap()["item"]["claim_digest"]
        .as_str()
        .unwrap()
        .to_string();
    sink(k, CLAIM, &[("item", "#2"), ("content", "other")]);
    let args = [
        ("item", "#2"),
        ("if_claim_digest", read2.as_str()),
        ("idempotency-key", "k-2"),
    ];
    assert!(try_verb(k, Verb::Sink, CLOSE, &args).is_err());
    assert!(try_verb(k, Verb::Sink, CLOSE, &args).is_err());
    assert!(close_events(k, &other).is_empty());
    assert_eq!(holders(k, &other), ["other"]);
}

#[test]
fn the_claim_digest_is_computed_from_the_json_fields() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    append_iri(k, "probe", &[]);
    sink(k, CLAIM, &[("item", "#1"), ("content", "worker-1")]);
    sink(
        k,
        "urn:iki:ledger:comment",
        &[("item", "#1"), ("content", "done"), ("handback", "true")],
    );
    let item = read(k);
    let claim = &item["claim"];
    let epoch = claim["epoch"].as_u64().map(|e| e.to_string());
    let awaiting = item["awaiting"]
        .as_str()
        .map(|a| format!("urn:iki:ledger:awaiting:{a}"));
    let computed = ikigai_ledger::model::claim_digest_of(&[
        claim["holder"].as_str(),
        claim["principal"].as_str(),
        epoch.as_deref(),
        awaiting.as_deref(),
    ]);
    assert_eq!(item["claim_digest"].as_str().unwrap(), computed);
    // And the Turtle face carries the same value.
    let turtle = source(k, ITEM, &[("as", "text/turtle")]);
    assert!(turtle.contains(&computed), "{turtle}");
}

#[test]
fn a_malformed_claim_digest_is_refused_by_name_and_other_writes_refuse_it() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    append_iri(k, "probe", &[]);
    let err = close(k, &[("if_claim_digest", "sha256:xyz")]).unwrap_err();
    assert!(
        matches!(&err, Error::InvalidArgument { name, .. } if name == "if_claim_digest"),
        "{err:?}"
    );
    let seen = claim_digest(k);
    let err = try_verb(
        k,
        Verb::Sink,
        "urn:iki:ledger:reopen",
        &[("item", "#1"), ("if_claim_digest", &seen)],
    )
    .unwrap_err();
    assert!(
        matches!(&err, Error::InvalidArgument { name, .. } if name == "if_claim_digest"),
        "{err:?}"
    );
    assert_eq!(read(k)["status"], "open");
}

#[test]
fn the_contract_lists_the_argument_on_close() {
    let (cell, _) = scheduled();
    let k = cell.get().unwrap();
    let meta = ok(k, Verb::Meta, CLOSE, &[]);
    assert!(meta.contains("if_claim_digest"), "{meta}");
}
