//! **Revisit dates, part 2** (ledger #4935, `docs/design/deferred-revisit.md`): the revisit
//! condition (`when=revisit` on the condition resource and its `revisit:met` Exists),
//! `deferred=triggered` and the condition half of `deferred=uncheckable`, the
//! `item:{id}:revisit` resource, and the item's plain and JSON faces.

mod common;

use common::*;
use ikigai_core::{Capability, Error, Kernel, Verb};

const DEFER: &str = "urn:iki:ledger:defer";
const ITEMS: &str = "urn:iki:ledger:items";
const COUNT: &str = "urn:iki:ledger:count";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

/// One requirement: every item that blocks this one is closed done.
const BLOCKERS_DONE: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
[] a ledger:Condition ;
   ledger:requires [ rdfs:label "the blocker is done" ; ledger:partyLink ledger:blocks ] ."#;

fn condition(number: &str) -> String {
    format!("urn:iki:ledger:item:{number}:condition")
}

fn revisit(number: &str) -> String {
    format!("urn:iki:ledger:item:{number}:revisit")
}

fn met(number: &str) -> String {
    format!("urn:iki:ledger:item:{number}:condition:use:revisit:met")
}

fn n(reference: &str) -> &str {
    reference.trim_start_matches('#')
}

fn declare(kernel: &Kernel, item: &str, turtle: &str) -> Result<String, Error> {
    try_verb(
        kernel,
        Verb::Sink,
        &condition(n(item)),
        &[("when", "revisit"), ("content", turtle)],
    )
}

fn raw(kernel: &Kernel, update: &str) {
    sink(kernel, "urn:iki:store:update", &[("content", update)]);
}

fn listed(kernel: &Kernel, mode: &str) -> (String, String) {
    (
        source(kernel, ITEMS, &[("deferred", mode)]),
        source(kernel, COUNT, &[("deferred", mode)])
            .trim()
            .to_string(),
    )
}

fn revisit_triples(kernel: &Kernel) -> String {
    select(
        kernel,
        &format!(
            "SELECT ?s ?p ?o WHERE {{ GRAPH ?g {{ {{ ?s <{NS}revisitWhen> ?o BIND(<{NS}revisitWhen> AS ?p) }} \
             UNION {{ ?s ?p ?o FILTER(CONTAINS(STR(?s), \":condition:revisit:\")) }} }} }}"
        ),
    )
}

/// A deferred item `#1` that `#2` blocks, with a revisit condition on its blocker.
fn blocked(kernel: &Kernel) -> (String, String) {
    let item = append(kernel, "Waiting on the parser", &[]);
    let blocker = append(kernel, "Fix the parser", &[]);
    sink(
        kernel,
        "urn:iki:ledger:link",
        &[("item", &blocker), ("content", &item), ("type", "blocks")],
    );
    sink(kernel, DEFER, &[("item", &item)]);
    let said = declare(kernel, &item, BLOCKERS_DONE).unwrap();
    assert!(
        said.starts_with("declared a revisit condition on #1 with 1 requirement (")
            && said.ends_with("); when it holds it asks for review and resumes nothing\n"),
        "{said}"
    );
    (item, blocker)
}

#[test]
fn a_revisit_condition_is_met_when_its_party_closes_done_and_resumes_nothing() {
    let kernel = kernel();
    let (item, blocker) = blocked(&kernel);
    assert_eq!(
        source(&kernel, &condition("1"), &[("when", "revisit")]),
        "#1: revisit condition not met; 0 of 1 requirement met. It asks for review and resumes \
         nothing.\nrequirement 1, the blocker is done: not met; 0 of 1 party done.\n  #2 Fix the \
         parser: open.\n"
    );
    assert_eq!(ok(&kernel, Verb::Exists, &met("1"), &[]), "false\n");
    assert_eq!(listed(&kernel, "triggered").1, "0");
    sink(
        &kernel,
        "urn:iki:ledger:close",
        &[("item", &blocker), ("reason", "done")],
    );
    assert_eq!(
        source(&kernel, &condition("1"), &[("when", "revisit")]),
        "#1: revisit condition met; 1 of 1 requirement met. It asks for review and resumes \
         nothing.\nrequirement 1, the blocker is done: met; 1 of 1 party done.\n  #2 Fix the \
         parser: done.\n"
    );
    assert_eq!(ok(&kernel, Verb::Exists, &met("1"), &[]), "true\n");
    let (list, count) = listed(&kernel, "triggered");
    assert!(list.contains("Waiting on the parser"), "{list}");
    assert_eq!(count, "1");
    // Triggered asks for review: the item stays deferred, and next does not offer it.
    assert!(source(&kernel, ITEMS, &[("deferred", "only")]).contains("Waiting on the parser"));
    let next = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(!next.contains("Waiting on the parser"), "{next}");
    // The close condition's own face and met are untouched by it.
    assert_eq!(
        source(&kernel, &condition("1"), &[]),
        "#1: no close condition. No ready condition.\n"
    );
    assert_eq!(
        ok(
            &kernel,
            Verb::Exists,
            "urn:iki:ledger:item:1:condition:use:close:met",
            &[]
        ),
        "false\n"
    );
    // The condition can be read as JSON.
    let doc: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        &condition("1"),
        &[("when", "revisit"), ("as", "application/json")],
    ))
    .unwrap();
    assert_eq!(doc["revisit"]["state"], "met");
    assert_eq!(doc["revisit"]["met"], true);
    assert_eq!(doc["revisit"]["deferred"], true);
    assert_eq!(
        doc["revisit"]["requirements"][0]["parties"][0]["status"],
        "done"
    );
    let _ = item;
}

#[test]
fn a_revisit_condition_takes_only_linked_item_requirements_on_a_deferred_item() {
    let kernel = kernel();
    let item = append(&kernel, "A", &[]);
    // Not deferred: refused in words, nothing written.
    match declare(&kernel, &item, BLOCKERS_DONE) {
        Err(Error::Conflict(text)) => assert_eq!(
            text,
            "#1 is not deferred, so a revisit condition on it would be ignored; defer it first \
             (sink urn:iki:ledger:defer item=#1). Nothing was written."
        ),
        other => panic!("{other:?}"),
    }
    assert!(!revisit_triples(&kernel).contains("revisit"));
    sink(&kernel, DEFER, &[("item", &item)]);
    let principal = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
[] a ledger:Condition ;
   ledger:requires [ rdfs:label "the owner says so" ;
                     ledger:partyPrincipal <urn:iki:host:gonk:client:owner> ] ."#;
    let overridable = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
[] a ledger:Condition ; ledger:overridable false ;
   ledger:requires [ rdfs:label "the blocker is done" ; ledger:partyLink ledger:blocks ] ."#;
    for (turtle, said) in [
        (
            principal,
            "requirement 1 has ledger:partyPrincipal; a revisit condition reads only the items \
             linked to its item, so give ledger:partyLink. Nothing was written.",
        ),
        (
            overridable,
            "ledger:overridable is about closing an item, and a revisit condition closes \
             nothing; leave it out. Nothing was written.",
        ),
    ] {
        match declare(&kernel, &item, turtle) {
            Err(Error::InvalidArgument { name, detail }) => {
                assert_eq!(name, "content");
                assert_eq!(detail, said);
            }
            other => panic!("{other:?}"),
        }
    }
    // The ready condition is still refused, naming both uses this release takes.
    match try_verb(
        &kernel,
        Verb::Sink,
        &condition("1"),
        &[("when", "ready"), ("content", BLOCKERS_DONE)],
    ) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "when");
            assert!(
                detail.contains("send when=close or when=revisit"),
                "{detail}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(!revisit_triples(&kernel).contains("revisit"));
    // Removing one that is not there says so.
    match try_verb(
        &kernel,
        Verb::Delete,
        &condition("1"),
        &[("when", "revisit")],
    ) {
        Err(Error::NotFound(text)) => assert_eq!(
            text,
            "#1 has no revisit condition, so there is nothing to remove; nothing was written."
        ),
        other => panic!("{other:?}"),
    }
    // And a declared one is removed.
    declare(&kernel, &item, BLOCKERS_DONE).unwrap();
    assert_eq!(
        delete(&kernel, &condition("1"), &[("when", "revisit")]),
        "removed the revisit condition from #1\n"
    );
    assert!(!revisit_triples(&kernel).contains("revisit"));
}

#[test]
fn a_condition_that_cannot_be_checked_is_uncheckable_never_met_nor_not_met() {
    let kernel = kernel();
    let (item, blocker) = blocked(&kernel);
    sink(
        &kernel,
        "urn:iki:ledger:close",
        &[("item", &blocker), ("reason", "done")],
    );
    assert_eq!(listed(&kernel, "triggered").1, "1");
    // A kind this host does not register, written by another host or a hand edit.
    raw(
        &kernel,
        &format!(
            "INSERT {{ GRAPH ?g {{ ?r <{NS}evidenceKind> <urn:iki:ledger:evidence-kind:name:nope> }} }} \
             WHERE {{ GRAPH ?g {{ ?c <{NS}requires> ?r . FILTER(CONTAINS(STR(?c), \":condition:revisit:\")) }} }}"
        ),
    );
    let why = "requirement 1 names the evidence kind nope, which this host does not register";
    assert_eq!(
        source(&kernel, &condition("1"), &[("when", "revisit")]),
        format!(
            "#1: revisit condition cannot be checked, because {why}. It asks for review and \
             resumes nothing.\n"
        )
    );
    match try_verb(&kernel, Verb::Exists, &met("1"), &[]) {
        Err(Error::Conflict(text)) => assert_eq!(
            text,
            format!(
                "#1's revisit condition cannot be checked, because {why}, so it is neither met \
                 nor not met. Read urn:iki:ledger:item:1:condition with when=revisit."
            )
        ),
        other => panic!("{other:?}"),
    }
    let (triggered, none) = listed(&kernel, "triggered");
    assert!(!triggered.contains("Waiting"), "{triggered}");
    assert_eq!(none, "0");
    let (unchecked, one) = listed(&kernel, "uncheckable");
    assert!(unchecked.contains("Waiting on the parser"), "{unchecked}");
    assert_eq!(one, "1");
    // A bad date as well is still one row.
    raw(
        &kernel,
        &format!(
            "INSERT {{ GRAPH ?g {{ ?i <{NS}revisitBy> \"soon\" }} }} \
             WHERE {{ GRAPH ?g {{ ?i <{NS}number> 1 }} }}"
        ),
    );
    assert_eq!(listed(&kernel, "uncheckable").1, "1");
    let _ = item;
}

#[test]
fn a_resume_removes_the_condition_and_a_fresh_deferral_removes_an_orphan() {
    let kernel = kernel();
    let (item, _) = blocked(&kernel);
    assert!(revisit_triples(&kernel).contains("revisitWhen"));
    delete(&kernel, DEFER, &[("item", &item)]);
    assert!(
        !revisit_triples(&kernel).contains("revisit"),
        "{}",
        revisit_triples(&kernel)
    );
    // An older host resumes by removing the flag alone: the condition is left behind.
    sink(&kernel, DEFER, &[("item", &item)]);
    declare(&kernel, &item, BLOCKERS_DONE).unwrap();
    raw(
        &kernel,
        &format!("DELETE WHERE {{ GRAPH ?g {{ ?i <{NS}deferred> ?d }} }}"),
    );
    // Every read ignores it.
    assert!(source(&kernel, &condition("1"), &[("when", "revisit")])
        .contains("It is ignored, since #1 is not deferred."));
    assert_eq!(ok(&kernel, Verb::Exists, &met("1"), &[]), "false\n");
    assert!(!source(&kernel, "urn:iki:ledger:item:1", &[]).contains("revisit"));
    // A fresh deferral clears it before it can trigger.
    sink(&kernel, DEFER, &[("item", &item)]);
    assert!(
        !revisit_triples(&kernel).contains("revisit"),
        "{}",
        revisit_triples(&kernel)
    );
    assert_eq!(
        source(&kernel, &condition("1"), &[("when", "revisit")]),
        "#1: no revisit condition.\n"
    );
    // A repeated deferral keeps one.
    declare(&kernel, &item, BLOCKERS_DONE).unwrap();
    sink(&kernel, DEFER, &[("item", &item)]);
    assert!(revisit_triples(&kernel).contains("revisitWhen"));
}

#[test]
fn the_revisit_resource_reads_replaces_and_removes_the_date() {
    let kernel = kernel();
    let item = append(&kernel, "A", &[]);
    assert_eq!(
        source(&kernel, &revisit("1"), &[]),
        "#1 is not deferred, so it has no revisit date.\n"
    );
    match try_verb(
        &kernel,
        Verb::Sink,
        &revisit("1"),
        &[("content", "2026-12-20")],
    ) {
        Err(Error::Conflict(text)) => assert_eq!(
            text,
            "#1 is not deferred, so a revisit date on it would be ignored; defer it with the \
             date instead (sink urn:iki:ledger:defer item=#1 revisit_by=2026-12-20). Nothing \
             was written."
        ),
        other => panic!("{other:?}"),
    }
    sink(&kernel, DEFER, &[("item", &item)]);
    assert_eq!(
        source(&kernel, &revisit("1"), &[]),
        "#1 is deferred, with no date.\n"
    );
    match try_verb(
        &kernel,
        Verb::Sink,
        &revisit("1"),
        &[("content", "2026-02-30")],
    ) {
        Err(Error::InvalidArgument { name, .. }) => assert_eq!(name, "content"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        sink(&kernel, &revisit("1"), &[("content", "2026-12-20")]),
        "#1 to revisit by 2026-12-20\n"
    );
    assert_eq!(
        sink(&kernel, &revisit("1"), &[("content", "2027-01-05")]),
        "#1 to revisit by 2027-01-05\n"
    );
    assert_eq!(
        source(&kernel, &revisit("1"), &[]),
        "#1 is deferred, to revisit by 2027-01-05.\n"
    );
    let doc: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        &revisit("1"),
        &[("as", "application/json")],
    ))
    .unwrap();
    assert_eq!(doc["deferred"], true);
    assert_eq!(doc["revisit_by"], "2027-01-05");
    assert_eq!(doc["state"], "dated");
    let due = source(
        &kernel,
        ITEMS,
        &[("deferred", "due"), ("as_of", "2027-01-05")],
    );
    assert!(due.contains("#1"), "{due}");
    assert_eq!(
        delete(&kernel, &revisit("1"), &[]),
        "removed the revisit date from #1; it stays deferred\n"
    );
    assert_eq!(
        source(&kernel, &revisit("1"), &[]),
        "#1 is deferred, with no date.\n"
    );
    match try_verb(&kernel, Verb::Delete, &revisit("1"), &[]) {
        Err(Error::NotFound(text)) => assert_eq!(
            text,
            "#1 has no revisit date, so there is nothing to remove; nothing was written."
        ),
        other => panic!("{other:?}"),
    }
    let history = source(&kernel, "urn:iki:ledger:item:1:history", &[]);
    let kinds: Vec<&str> = history
        .lines()
        .skip(1)
        .filter_map(|line| line.split("  ").nth(1))
        .map(|what| what.split(" by ").next().unwrap_or(what))
        .collect();
    assert_eq!(
        kinds,
        ["defer", "revisit", "revisit", "unrevisit"],
        "{history}"
    );
    // A malformed stored date is said in words.
    raw(
        &kernel,
        &format!(
            "INSERT {{ GRAPH ?g {{ ?i <{NS}revisitBy> \"2026-02-30\"^^<http://www.w3.org/2001/XMLSchema#date> }} }} \
             WHERE {{ GRAPH ?g {{ ?i <{NS}number> 1 }} }}"
        ),
    );
    assert_eq!(
        source(&kernel, &revisit("1"), &[]),
        "#1 is deferred, and its revisit date cannot be checked, because it holds 2026-02-30, \
         which is not a calendar date.\n"
    );
}

#[test]
fn the_item_faces_show_the_date_and_the_condition_and_nothing_otherwise() {
    let kernel = kernel();
    let (item, blocker) = blocked(&kernel);
    let plain_item = append(&kernel, "Plain", &[]);
    let undated = append(&kernel, "Undated", &[]);
    sink(&kernel, DEFER, &[("item", &undated)]);
    // Before: an item with neither, and a deferred one with neither, say nothing of revisits.
    for reference in [&plain_item, &undated, &blocker] {
        let detail = source(
            &kernel,
            &format!("urn:iki:ledger:item:{}", n(reference)),
            &[],
        );
        assert!(!detail.contains("revisit"), "{detail}");
        let doc = source(
            &kernel,
            &format!("urn:iki:ledger:item:{}", n(reference)),
            &[("as", "application/json")],
        );
        assert!(!doc.contains("revisit"), "{doc}");
    }
    sink(&kernel, &revisit("1"), &[("content", "2026-12-20")]);
    let detail = source(&kernel, "urn:iki:ledger:item:1", &[]);
    assert!(
        detail.contains(
            "revisit by: 2026-12-20\nrevisit condition: not met; it asks for review and resumes \
             nothing. Read urn:iki:ledger:item:1:condition with when=revisit\n"
        ),
        "{detail}"
    );
    let doc: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        "urn:iki:ledger:item:1",
        &[("as", "application/json")],
    ))
    .unwrap();
    assert_eq!(doc["revisit"]["by"], "2026-12-20");
    assert_eq!(doc["conditions"]["revisit"]["met"], false);
    assert!(doc["conditions"]["close"].is_null());
    sink(
        &kernel,
        "urn:iki:ledger:close",
        &[("item", &blocker), ("reason", "done")],
    );
    let detail = source(&kernel, "urn:iki:ledger:item:1", &[]);
    assert!(
        detail.contains("revisit condition: met; it asks for review"),
        "{detail}"
    );
    let _ = item;
}

#[test]
fn if_revisit_by_none_matches_a_date_left_on_an_item_that_is_not_deferred() {
    let kernel = kernel();
    let a = append_iri(&kernel, "leftover", &[]);
    sink(
        &kernel,
        DEFER,
        &[("item", &a), ("revisit_by", "2026-12-20")],
    );
    // An older host resumed the item by removing only the flag, not the date.
    raw(
        &kernel,
        &format!("DELETE WHERE {{ GRAPH ?g {{ <{a}> <{NS}deferred> ?d }} }}"),
    );
    // The vocabulary says that date is ignored, so `none` matches it.
    let answer = sink(
        &kernel,
        DEFER,
        &[
            ("item", &a),
            ("revisit_by", "2027-01-05"),
            ("if_revisit_by", "none"),
        ],
    );
    assert!(answer.contains("to revisit by 2027-01-05"), "{answer}");
    let dates = select(
        &kernel,
        &format!("SELECT ?d WHERE {{ GRAPH ?g {{ <{a}> <{NS}revisitBy> ?d }} }}"),
    );
    assert!(
        dates.contains("2027-01-05") && !dates.contains("2026-12-20"),
        "{dates}"
    );
    // On a deferred item a stored date still refuses `none`, with nothing written.
    match try_verb(
        &kernel,
        Verb::Sink,
        DEFER,
        &[
            ("item", &a),
            ("revisit_by", "2028-01-01"),
            ("if_revisit_by", "none"),
        ],
    ) {
        Err(Error::Conflict(text)) => assert!(text.contains("2027-01-05"), "{text}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_filter_clauses_doc_comment_sits_on_the_function() {
    // Part 1 put a const between `filter_clauses`'s doc comment and the function, so rustdoc
    // attached the doc to the const.
    let source = include_str!("../src/model.rs");
    let at = source.find("\nfn filter_clauses(").unwrap();
    let doc_start = source[..at]
        .rfind("/// The WHERE-clause fragment a [`Filter`] becomes.")
        .unwrap();
    let between = &source[doc_start..at];
    assert!(
        between.lines().all(|line| line.starts_with("///")),
        "{between}"
    );
}

fn narrow(verbs: &[&str]) -> Capability {
    let mut scopes: Vec<String> = verbs
        .iter()
        .map(|verb| format!("urn:cap:ledger:{verb}:default"))
        .collect();
    scopes.push(graph_read("default"));
    scopes.push(graph_write("default"));
    Capability::scoped(scopes)
}

#[test]
fn the_grants_the_design_names_are_the_ones_enforced() {
    let kernel = kernel();
    let item = append(&kernel, "A", &[]);
    sink(&kernel, DEFER, &[("item", &item)]);
    let (reader, writer) = (narrow(&["read"]), narrow(&["write"]));
    let denied = |result: Result<String, Error>| matches!(result, Err(Error::Denied(_)));
    // The revisit resource: Source under read:, Sink and Delete under write:.
    assert!(try_as(&kernel, &reader, Verb::Source, &revisit("1"), &[]).is_ok());
    assert!(denied(try_as(
        &kernel,
        &writer,
        Verb::Source,
        &revisit("1"),
        &[]
    )));
    let date = [("content", "2026-12-20")];
    assert!(denied(try_as(
        &kernel,
        &reader,
        Verb::Sink,
        &revisit("1"),
        &date
    )));
    assert!(try_as(&kernel, &writer, Verb::Sink, &revisit("1"), &date).is_ok());
    assert!(denied(try_as(
        &kernel,
        &reader,
        Verb::Delete,
        &revisit("1"),
        &[]
    )));
    assert!(try_as(&kernel, &writer, Verb::Delete, &revisit("1"), &[]).is_ok());
    // The condition with when=revisit: Sink and Delete under write:, Source under read:.
    let declare = [("when", "revisit"), ("content", BLOCKERS_DONE)];
    assert!(denied(try_as(
        &kernel,
        &reader,
        Verb::Sink,
        &condition("1"),
        &declare
    )));
    assert!(try_as(&kernel, &writer, Verb::Sink, &condition("1"), &declare).is_ok());
    let when = [("when", "revisit")];
    assert!(try_as(&kernel, &reader, Verb::Source, &condition("1"), &when).is_ok());
    assert!(denied(try_as(
        &kernel,
        &writer,
        Verb::Source,
        &condition("1"),
        &when
    )));
    // Its met Exists under read:.
    assert!(try_as(&kernel, &reader, Verb::Exists, &met("1"), &[]).is_ok());
    assert!(denied(try_as(
        &kernel,
        &writer,
        Verb::Exists,
        &met("1"),
        &[]
    )));
    assert!(denied(try_as(
        &kernel,
        &reader,
        Verb::Delete,
        &condition("1"),
        &when
    )));
    assert!(try_as(&kernel, &writer, Verb::Delete, &condition("1"), &when).is_ok());
    // The review listings and their counts under read:.
    for mode in ["triggered", "uncheckable"] {
        for iri in [ITEMS, COUNT] {
            assert!(try_as(&kernel, &reader, Verb::Source, iri, &[("deferred", mode)]).is_ok());
            assert!(denied(try_as(
                &kernel,
                &writer,
                Verb::Source,
                iri,
                &[("deferred", mode)]
            )));
        }
    }
}
