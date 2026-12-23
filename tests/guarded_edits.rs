//! The item digest is a comparison with the fields a caller read (ledger #5187).
mod common;

use common::*;
use ikigai_core::{Capability, Error, Fallback, Kernel, Space, Verb};
use ikigai_ledger::{vocabulary as v, SpaceConfig};
use ikigai_store::DurableStore;
use serde_json::Value;
use std::sync::Arc;

const ITEM: &str = "urn:iki:ledger:item:1";
const CLOSE: &str = "urn:iki:ledger:close";
const REOPEN: &str = "urn:iki:ledger:reopen";
const CLAIM: &str = "urn:iki:ledger:claim";
const JSON: &str = "application/json";
const LIVE: &str = "urn:iki:ledger:graph:default";
const STALE: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

fn item(k: &Kernel) -> Value {
    serde_json::from_str::<Value>(&source(k, ITEM, &[("as", JSON)])).unwrap()["item"].clone()
}
fn digest(k: &Kernel) -> String {
    item(k)["digest"].as_str().unwrap().into()
}
fn graph(k: &Kernel) -> String {
    let all = select(
        k,
        "SELECT ?g ?s ?p ?o WHERE { GRAPH ?g { ?s ?p ?o } } ORDER BY ?g ?s ?p ?o",
    );
    assert!(!all.contains(v::CONDITION_HELD));
    assert!(!all.contains(v::DIGEST));
    all
}
fn refused(k: &Kernel, verb: Verb, target: &str, args: &[(&str, &str)]) -> String {
    let before = graph(k);
    let result = try_verb(k, verb, target, args);
    assert_eq!(before, graph(k), "{target}");
    let Err(Error::Conflict(message)) = result else {
        panic!("{result:?}")
    };
    message
}

#[test]
fn rust_matches_store_sha256_and_both_faces() {
    let k = kernel();
    append(&k, "No body", &[]);
    let absent = digest(&k);
    // Only a matching SHA256 inside the store can write each of these events.
    sink(&k, ITEM, &[("content", "No body"), ("if_digest", &absent)]);
    assert_eq!(absent, digest(&k), "empty and absent");
    sink(
        &k,
        ITEM,
        &[
            ("content", "📚:β\n\nline 1\n𐐀:line 2"),
            ("priority", "0"),
            ("revision", "π:🚀"),
            ("if_digest", &absent),
        ],
    );
    let open = digest(&k);
    assert_ne!(absent, open);
    let row = item(&k);
    assert_eq!(row["title"], "📚:β");
    assert_eq!(row["body"], "line 1\n𐐀:line 2");
    assert_eq!(row["priority"], 0);
    assert_eq!(row["revision"], "π:🚀");
    let mut previous = open;
    for (reason, _) in v::CLOSE_REASONS {
        sink(
            &k,
            CLOSE,
            &[("item", "1"), ("reason", reason), ("if_digest", &previous)],
        );
        let d = digest(&k);
        assert_ne!(d, previous);
        let turtle = source(&k, ITEM, &[("as", "text/turtle")]);
        assert!(
            turtle.contains(&format!("ledger:digest \"{d}\"")),
            "{turtle}"
        );
        assert!(!source(&k, ITEM, &[]).contains(&d));
        sink(&k, ITEM, &[("revision", "π:🚀"), ("if_digest", &d)]);
        assert_eq!(digest(&k), d);
        previous = d;
        graph(&k);
    }
}

#[test]
fn mismatches_leave_every_graph_unchanged_and_report_both_values() {
    let k = kernel();
    append(&k, "Original", &[]);
    let old = digest(&k);
    let writer = Capability::scoped(vec![
        "urn:cap:ledger:write:default".to_string(),
        graph_read("default"),
        graph_write("default"),
    ])
    .with_principal("urn:test:ben")
    .unwrap();
    try_as(&k, &writer, Verb::Sink, ITEM, &[("content", "Changed")]).unwrap();
    let held = digest(&k);
    let at = item(&k)["modified"].as_str().unwrap().to_string();
    for (verb, target, action, args) in [
        (
            Verb::Sink,
            ITEM,
            "edited",
            vec![
                ("content", "X\n\nY"),
                ("priority", "3"),
                ("revision", "a"),
                ("about", "urn:test:x"),
            ],
        ),
        (
            Verb::Sink,
            CLOSE,
            "closed",
            vec![
                ("item", "1"),
                ("content", "note"),
                ("evidence", "urn:test:e"),
            ],
        ),
        (
            Verb::Sink,
            REOPEN,
            "reopened",
            vec![("item", "1"), ("content", "note")],
        ),
        (Verb::Delete, ITEM, "deleted", vec![("reason", "obsolete")]),
    ] {
        let mut args = args;
        args.push(("if_digest", &old));
        let message = refused(&k, verb, target, &args);
        assert_eq!(message,format!("#1 was not {action} because the write expected digest {old} and #1 holds {held}, last changed at {at} by urn:test:ben, so nothing was written — read #1 again and retry with its new digest if the change is still wanted."));
        args.push(("as", JSON));
        let error: Value = serde_json::from_str(&refused(&k, verb, target, &args)).unwrap();
        assert_eq!(error["expected"], old);
        assert_eq!(error["held"], held);
        assert_eq!(error["message"], message);
    }
}

#[test]
fn discovery_validation_and_transport() {
    let k = kernel();
    append(&k, "Original", &[]);
    for (verb, target, mut args) in [
        (Verb::Sink, ITEM, vec![("content", "New")]),
        (Verb::Sink, CLOSE, vec![("item", "1")]),
        (Verb::Sink, REOPEN, vec![("item", "1")]),
        (Verb::Delete, ITEM, vec![]),
    ] {
        let meta = ok(&k, Verb::Meta, target, &[]);
        assert!(meta.contains("if_digest"), "{meta}");
        if target == ITEM {
            assert!(meta.matches("if_digest").count() >= 2 && meta.contains("epoch"));
        }
        for (name, value) in [
            ("priorty", "1"),
            ("if_digest", ""),
            ("if_digest", "bad"),
            ("if_digest", &STALE[7..]),
            ("if_digest", &STALE.replace('0', "g")),
        ] {
            let before = graph(&k);
            let mut invalid = args.clone();
            invalid.push((name, value));
            let result = try_verb(&k, verb, target, &invalid);
            assert!(
                matches!(&result,Err(Error::InvalidArgument{name:n,..}) if n==name),
                "{result:?}"
            );
            assert_eq!(before, graph(&k));
        }
        let d = digest(&k);
        args.extend([
            ("if_digest", d.as_str()),
            ("received", "now"),
            ("client", "client"),
            ("principal", "principal"),
            ("content-type", "text/plain"),
        ]);
        ok(&k, verb, target, &args);
        graph(&k);
    }
    assert!(!graph(&k).contains("conditionHeld"));
}

#[test]
fn two_titles_have_no_digest_and_cannot_be_guarded() {
    let k = kernel();
    let iri = append_iri(&k, "First", &[]);
    let d = digest(&k);
    sink(
        &k,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "INSERT DATA {{ GRAPH <{LIVE}> {{ <{iri}> <{}> \"Second\" }} }}",
                v::ext::TITLE
            ),
        )],
    );
    assert_eq!(item(&k).get("digest"), Some(&Value::Null));
    assert!(!source(&k, ITEM, &[("as", "text/turtle")]).contains("ledger:digest"));
    assert!(refused(
        &k,
        Verb::Sink,
        ITEM,
        &[("content", "Third"), ("if_digest", &d)]
    )
    .contains("multiple values"));
    sink(&k, ITEM, &[("content", "Third")]);
    assert_ne!(digest(&k), d);
}

#[test]
fn epoch_before_digest_and_condition_before_digest() {
    let k = kernel();
    append(&k, "Claimed", &[]);
    let d = digest(&k);
    sink(&k, CLAIM, &[("item", "1"), ("content", "owner")]);
    assert_eq!(d, digest(&k));
    for (epoch, expected) in [("2", &*d), ("1", STALE), ("2", STALE)] {
        let msg = refused(
            &k,
            Verb::Sink,
            ITEM,
            &[
                ("content", "Changed"),
                ("epoch", epoch),
                ("if_digest", expected),
            ],
        );
        assert_eq!(msg.contains("epoch"), epoch == "2", "{msg}");
        assert_eq!(msg.contains("expected digest"), expected == STALE, "{msg}");
        if epoch == "2" && expected == STALE {
            assert!(msg.find("epoch") < msg.find("expected digest"));
        }
    }
    sink(
        &k,
        ITEM,
        &[("content", "Edited"), ("if_digest", &d), ("epoch", "1")],
    );
    let d = digest(&k);
    append(&k, "Child", &[]);
    sink(
        &k,
        "urn:iki:ledger:link",
        &[("item", "2"), ("content", "1"), ("type", "parent")],
    );
    sink(
        &k,
        "urn:iki:ledger:item:1:condition",
        &[(
            "content",
            r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
 @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
 [] a ledger:Condition ; ledger:requires [ rdfs:label "each child is done" ; ledger:partyLink ledger:parent ] ."#,
        )],
    );
    let msg = refused(
        &k,
        Verb::Sink,
        CLOSE,
        &[("item", "1"), ("epoch", "2"), ("if_digest", STALE)],
    );
    assert!(msg.find("epoch").unwrap() < msg.find("close condition").unwrap());
    assert!(msg.find("close condition").unwrap() < msg.find("expected digest").unwrap());
    assert!(
        refused(&k, Verb::Sink, CLOSE, &[("item", "1"), ("if_digest", &d)])
            .contains("close condition")
    );
    sink(&k, CLOSE, &[("item", "2")]);
    sink(
        &k,
        CLOSE,
        &[("item", "1"), ("epoch", "1"), ("if_digest", &d)],
    );
    assert_eq!(item(&k)["status"], "closed");
    graph(&k);
}

#[test]
fn old_store_has_digests_on_first_read_and_needs_no_migration() {
    let k = kernel();
    sink(
        &k,
        "urn:iki:store:load",
        &[
            ("content", include_str!("fixtures/ledger-0.26.3.nq")),
            ("format", "application/n-quads"),
        ],
    );
    let before = graph(&k);
    let listing: Value = serde_json::from_str(&source(
        &k,
        "urn:iki:ledger:items",
        &[("as", JSON), ("status", "all")],
    ))
    .unwrap();
    let rows = listing["items"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for row in rows {
        let d = row["digest"].as_str().unwrap();
        assert_eq!(d.len(), 71);
        let detail: Value =
            serde_json::from_str(&source(&k, row["iri"].as_str().unwrap(), &[("as", JSON)]))
                .unwrap();
        assert_eq!(detail["item"]["digest"], d);
    }
    assert_eq!(graph(&k), before);
    sink(
        &k,
        ITEM,
        &[("content", "Changed"), ("if_digest", &digest(&k))],
    );
}

#[test]
fn dated_edit_moves_digest_while_modified_stays_put() {
    let participants = "urn:test:participants";
    let importer = "urn:test:importer";
    let ledger = ikigai_ledger::space_with(SpaceConfig::default().participants(participants));
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ledger),
    ]);
    let k = Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()));
    sink(&k,"urn:iki:store:update",&[("content",&format!("INSERT DATA {{ GRAPH <{participants}> {{ <{importer}> a <https://ikigai-rs.dev/ns/ledger#Importer> }} }}"))]);
    let cap = Capability::scoped(vec![
        format!("urn:cap:store:read:graph:{participants}"),
        "urn:cap:ledger:write:default".into(),
        graph_read("default"),
        graph_write("default"),
    ])
    .with_principal(importer)
    .unwrap();
    try_as(
        &k,
        &cap,
        Verb::Sink,
        "urn:iki:ledger:append",
        &[
            ("content", "Imported"),
            ("created", "2020-01-01T00:00:00Z"),
            ("modified", "2020-02-01T00:00:00Z"),
        ],
    )
    .unwrap();
    let before = item(&k);
    try_as(
        &k,
        &cap,
        Verb::Sink,
        ITEM,
        &[
            ("content", "Corrected"),
            ("created", "2020-01-15T00:00:00Z"),
            ("if_digest", &digest(&k)),
        ],
    )
    .unwrap();
    assert_eq!(item(&k)["modified"], before["modified"]);
    assert_ne!(item(&k)["digest"], before["digest"]);
}

#[test]
fn a_refusal_does_not_leave_a_replay_record() {
    let k = kernel();
    append(&k, "Original", &[]);
    for target in [CLOSE, REOPEN] {
        refused(
            &k,
            Verb::Sink,
            target,
            &[
                ("item", "1"),
                ("if_digest", STALE),
                ("content", "note"),
                ("idempotency-key", "test-key"),
            ],
        );
    }
}

#[test]
fn guarded_reopen_notes_and_replays_land_once() {
    let k = kernel();
    append(&k, "Original", &[]);
    for (closed, key) in [(false, "already-open"), (true, "reopening")] {
        if closed {
            sink(&k, CLOSE, &[("item", "1")]);
        }
        let d = digest(&k);
        let args = [
            ("item", "1"),
            ("content", "note"),
            ("if_digest", &d),
            ("idempotency-key", key),
        ];
        let answer = sink(&k, REOPEN, &args);
        let after = graph(&k);
        assert_eq!(sink(&k, REOPEN, &args), answer);
        assert_eq!(after, graph(&k));
        assert_eq!(
            item(&k)["comments"].as_array().unwrap().len(),
            if closed { 2 } else { 1 }
        );
    }
}

#[test]
fn item_delete_accepts_empty_inline_content_from_the_command_line() {
    let k = kernel();
    append(&k, "Obsolete", &[]);
    let answer = delete(&k, ITEM, &[("content", "")]);
    assert!(answer.starts_with("deleted #1 "), "{answer}");
    assert!(matches!(
        try_verb(&k, Verb::Source, ITEM, &[]),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn empty_delete_content_preserves_the_digest_check() {
    let k = kernel();
    append(&k, "Original", &[]);
    let old = digest(&k);
    sink(&k, ITEM, &[("content", "Changed")]);
    let current = digest(&k);
    let message = refused(
        &k,
        Verb::Delete,
        ITEM,
        &[("content", ""), ("if_digest", &old)],
    );
    assert!(message.contains(&current), "{message}");
    delete(&k, ITEM, &[("content", ""), ("if_digest", &current)]);
    assert!(matches!(
        try_verb(&k, Verb::Source, ITEM, &[]),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn empty_delete_content_preserves_the_reason() {
    let k = kernel();
    append(&k, "Original", &[]);
    delete(&k, ITEM, &[("content", ""), ("reason", "obsolete")]);
    assert!(graph(&k).contains("obsolete"));
}

#[test]
fn item_delete_refuses_nonempty_content_and_other_undeclared_arguments() {
    let k = kernel();
    append(&k, "Original", &[]);
    let before = graph(&k);
    for (name, args) in [
        ("content", vec![("content", "text")]),
        ("content", vec![("content", " ")]),
        ("extra", vec![("content", ""), ("extra", "")]),
    ] {
        let result = try_verb(&k, Verb::Delete, ITEM, &args);
        let Err(Error::InvalidArgument {
            name: invalid,
            detail,
        }) = result
        else {
            panic!("{result:?}");
        };
        assert_eq!(invalid, name);
        assert_eq!(detail, "this write accepts only the inputs listed by Meta and the transport arguments content-type, received, client and principal, so remove this argument and try again");
        assert_eq!(before, graph(&k));
    }
}
