//! **Revisit dates, part 2** (ledger #4935, `docs/design/deferred-revisit.md`): the revisit
//! condition (`when=revisit` and its `revisit:met` Exists), `deferred=triggered` and the
//! condition half of `deferred=uncheckable`, the `item:{id}:revisit` resource, the item's
//! faces, and `if_revisit_by=none` on an item that is not deferred.

mod common;

use common::*;
use ikigai_core::{Capability, Error, Verb};

const DEFER: &str = "urn:iki:ledger:defer";
const ITEMS: &str = "urn:iki:ledger:items";
const COUNT: &str = "urn:iki:ledger:count";
const NEXT: &str = "urn:iki:ledger:next";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

const ONE_CHILD: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
[] a ledger:Condition ;
   ledger:requires [ rdfs:label "each child is done" ; ledger:partyLink ledger:parent ] ."#;

const A_PRINCIPAL: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
[] a ledger:Condition ;
   ledger:requires [ rdfs:label "the owner looked" ;
                     ledger:partyPrincipal <urn:iki:host:gonk:client:owner> ] ."#;

fn number(item: &str) -> &str {
    item.trim_start_matches('#')
}

fn condition(item: &str) -> String {
    format!("urn:iki:ledger:item:{}:condition", number(item))
}

fn revisit(item: &str) -> String {
    format!("urn:iki:ledger:item:{}:revisit", number(item))
}

fn met(item: &str) -> String {
    format!(
        "urn:iki:ledger:item:{}:condition:use:revisit:met",
        number(item)
    )
}

fn declare(kernel: &ikigai_core::Kernel, item: &str, turtle: &str) -> Result<String, Error> {
    try_verb(
        kernel,
        Verb::Sink,
        &condition(item),
        &[("when", "revisit"), ("content", turtle)],
    )
}

fn child_of(kernel: &ikigai_core::Kernel, parent: &str, title: &str) -> String {
    let child = append(kernel, title, &[]);
    sink(
        kernel,
        "urn:iki:ledger:link",
        &[("item", &child), ("content", parent), ("type", "parent")],
    );
    child
}

fn deferred(kernel: &ikigai_core::Kernel, mode: &str) -> String {
    source(kernel, ITEMS, &[("deferred", mode)])
}

fn counted(kernel: &ikigai_core::Kernel, mode: &str) -> String {
    source(kernel, COUNT, &[("deferred", mode)])
        .trim()
        .to_string()
}

#[test]
fn a_revisit_condition_triggers_when_it_holds_and_never_resumes_the_item() {
    let kernel = kernel();
    let a = append(&kernel, "Waiting on a child", &[]);
    sink(&kernel, DEFER, &[("item", &a)]);
    let child = child_of(&kernel, &a, "The child");
    let answer = declare(&kernel, &a, ONE_CHILD).unwrap();
    assert!(
        answer.contains("declared a revisit condition on #1"),
        "{answer}"
    );
    let stored = select(
        &kernel,
        &format!("SELECT ?c WHERE {{ GRAPH ?g {{ ?i <{NS}revisitWhen> ?c }} }}"),
    );
    assert!(stored.contains(":condition:revisit:"), "{stored}");
    let stuck = format!(
        "urn:iki:ledger:item:{}:condition:use:revisit:stuck",
        number(&a)
    );
    match try_verb(&kernel, Verb::Exists, &stuck, &[]) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "use");
            assert_eq!(
                detail,
                "`stuck` is available for a close condition; ask about close."
            );
        }
        other => panic!("expected InvalidArgument, got {other:?}"),
    }
    // Not met: not triggered, and the Exists says false.
    assert_eq!(ok(&kernel, Verb::Exists, &met(&a), &[]).trim(), "false");
    assert!(!deferred(&kernel, "triggered").contains("Waiting on a child"));
    assert_eq!(counted(&kernel, "triggered"), "0");
    let face = source(&kernel, &condition(&a), &[("when", "revisit")]);
    assert!(face.contains("revisit condition not met"), "{face}");
    // The child closes done: met and triggered, and the item stays deferred.
    sink(&kernel, "urn:iki:ledger:close", &[("item", &child)]);
    assert_eq!(ok(&kernel, Verb::Exists, &met(&a), &[]).trim(), "true");
    let listed = deferred(&kernel, "triggered");
    assert!(listed.contains("Waiting on a child"), "{listed}");
    assert_eq!(counted(&kernel, "triggered"), "1");
    let detail = source(&kernel, &format!("urn:iki:ledger:item:{}", number(&a)), &[]);
    assert!(
        detail.contains("revisit: no date; condition met"),
        "{detail}"
    );
    let still = deferred(&kernel, "only");
    assert!(still.contains("Waiting on a child"), "{still}");
    // `next` never evaluates it: a deferred item is still not offered.
    let next = source(&kernel, NEXT, &[]);
    assert!(!next.contains("Waiting on a child"), "{next}");
    // Resuming removes the condition with the date.
    delete(&kernel, DEFER, &[("item", &a)]);
    let gone = select(
        &kernel,
        &format!("SELECT ?c WHERE {{ GRAPH ?g {{ ?i <{NS}revisitWhen> ?c }} }}"),
    );
    assert!(!gone.contains("revisit"), "{gone}");
}

#[test]
fn only_the_close_conditions_linked_item_variant_is_accepted_and_only_on_a_deferral() {
    let kernel = kernel();
    let a = append(&kernel, "A", &[]);
    // Not deferred: refused, nothing written.
    match declare(&kernel, &a, ONE_CHILD) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "when");
            assert!(detail.contains("#1 is not deferred"), "{detail}");
            assert!(detail.contains("Nothing was written"), "{detail}");
        }
        other => panic!("expected InvalidArgument, got {other:?}"),
    }
    sink(&kernel, DEFER, &[("item", &a)]);
    match declare(&kernel, &a, A_PRINCIPAL) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "content");
            assert!(detail.contains("names principals"), "{detail}");
        }
        other => panic!("expected InvalidArgument, got {other:?}"),
    }
    declare(&kernel, &a, ONE_CHILD).unwrap();
    // The close condition is untouched by a revisit declaration.
    let close = source(&kernel, &condition(&a), &[]);
    assert!(close.contains("no close condition"), "{close}");
    // Removed with when=revisit.
    let removed = delete(&kernel, &condition(&a), &[("when", "revisit")]);
    assert!(
        removed.contains("removed the revisit condition from #1"),
        "{removed}"
    );
}

#[test]
fn a_condition_that_cannot_be_checked_is_uncheckable_never_triggered() {
    let kernel = kernel();
    let a = append(&kernel, "Two conditions", &[]);
    let iri = select(
        &kernel,
        &format!("SELECT ?i WHERE {{ GRAPH ?g {{ ?i <{NS}number> 1 }} }}"),
    );
    let iri: serde_json::Value = serde_json::from_str(&iri).unwrap();
    let iri = iri["results"]["bindings"][0]["i"]["value"]
        .as_str()
        .unwrap()
        .to_string();
    sink(&kernel, DEFER, &[("item", &a)]);
    declare(&kernel, &a, ONE_CHILD).unwrap();
    // A second condition, as a hand edit or an older writer might leave.
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ <{iri}> <{NS}revisitWhen> <{iri}:condition:revisit:extra> }} }}"
            ),
        )],
    );
    assert!(!deferred(&kernel, "triggered").contains("Two conditions"));
    let uncheckable = deferred(&kernel, "uncheckable");
    assert!(uncheckable.contains("Two conditions"), "{uncheckable}");
    assert_eq!(counted(&kernel, "uncheckable"), "1");
    // The Exists refuses rather than answering false.
    match try_verb(&kernel, Verb::Exists, &met(&a), &[]) {
        Err(Error::Conflict(text)) => {
            assert!(text.contains("cannot be checked, because"), "{text}")
        }
        other => panic!("expected Conflict, got {other:?}"),
    }
    let face = source(&kernel, &revisit(&a), &[("as", "application/json")]);
    let json: serde_json::Value = serde_json::from_str(&face).unwrap();
    assert_eq!(json["condition"]["signal"], "cannot-check", "{face}");
    // A date that cannot be checked and a condition that cannot be checked are one row.
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ <{iri}> <{NS}revisitBy> \"2026-02-30\"^^<http://www.w3.org/2001/XMLSchema#date> }} }}"
            ),
        )],
    );
    assert_eq!(counted(&kernel, "uncheckable"), "1");
}

#[test]
fn the_revisit_resource_reads_replaces_and_removes_the_date() {
    let kernel = kernel();
    let a = append(&kernel, "A", &[]);
    let plain = source(&kernel, &revisit(&a), &[]);
    assert_eq!(
        plain,
        "#1 is not deferred, so it has no revisit date or condition\n"
    );
    sink(
        &kernel,
        DEFER,
        &[("item", &a), ("revisit_by", "2026-12-20")],
    );
    let plain = source(&kernel, &revisit(&a), &[]);
    assert_eq!(
        plain,
        "#1 is deferred, revisit by 2026-12-20; revisit condition: none\n"
    );
    let answer = sink(&kernel, &revisit(&a), &[("content", "2027-01-05")]);
    assert_eq!(answer, "#1 stays deferred, to revisit by 2027-01-05\n");
    let json: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        &revisit(&a),
        &[("as", "application/json")],
    ))
    .unwrap();
    assert_eq!(json["deferred"], true);
    // One shape in both JSON faces (ledger #4935, the review of PR 183): `revisit_by` is the
    // one date or null, and `dates` holds every stored value.
    assert_eq!(json["revisit_by"], "2027-01-05", "{json}");
    assert_eq!(json["dates"], serde_json::json!(["2027-01-05"]), "{json}");
    // The item's faces carry it too.
    let detail = source(&kernel, &format!("urn:iki:ledger:item:{}", number(&a)), &[]);
    assert!(
        detail.contains("revisit: revisit by 2027-01-05; condition none"),
        "{detail}"
    );
    let doc: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        &format!("urn:iki:ledger:item:{}", number(&a)),
        &[("as", "application/json")],
    ))
    .unwrap();
    assert_eq!(doc["revisit"]["revisit_by"], "2027-01-05", "{doc}");
    let answer = delete(&kernel, &revisit(&a), &[]);
    assert_eq!(answer, "#1 stays deferred, with no revisit date\n");
    assert!(deferred(&kernel, "undated").contains(" A"));
    // A malformed date is refused naming the argument.
    match try_verb(
        &kernel,
        Verb::Sink,
        &revisit(&a),
        &[("content", "2026-13-01")],
    ) {
        Err(Error::InvalidArgument { name, .. }) => assert_eq!(name, "content"),
        other => panic!("expected InvalidArgument, got {other:?}"),
    }
    // An item that is not deferred takes no date here.
    delete(&kernel, DEFER, &[("item", &a)]);
    assert!(try_verb(
        &kernel,
        Verb::Sink,
        &revisit(&a),
        &[("content", "2027-01-05")]
    )
    .is_err());
}

#[test]
fn an_item_that_is_not_deferred_keeps_its_faces() {
    let kernel = kernel();
    let a = append(&kernel, "A", &[]);
    let detail = source(&kernel, &format!("urn:iki:ledger:item:{}", number(&a)), &[]);
    assert!(!detail.contains("revisit"), "{detail}");
    let doc = source(
        &kernel,
        &format!("urn:iki:ledger:item:{}", number(&a)),
        &[("as", "application/json")],
    );
    assert!(!doc.contains("\"revisit\""), "{doc}");
}

#[test]
fn if_revisit_by_none_ignores_a_leftover_date_on_an_item_that_is_not_deferred() {
    let kernel = kernel();
    let a = append(&kernel, "Leftover", &[]);
    let iri: serde_json::Value = serde_json::from_str(&select(
        &kernel,
        &format!("SELECT ?i WHERE {{ GRAPH ?g {{ ?i <{NS}number> 1 }} }}"),
    ))
    .unwrap();
    let iri = iri["results"]["bindings"][0]["i"]["value"]
        .as_str()
        .unwrap()
        .to_string();
    // A date an older host left behind on resume.
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ <{iri}> <{NS}revisitBy> \"2026-01-01\"^^<http://www.w3.org/2001/XMLSchema#date> }} }}"
            ),
        )],
    );
    let answer = sink(
        &kernel,
        DEFER,
        &[
            ("item", &a),
            ("revisit_by", "2026-12-20"),
            ("if_revisit_by", "none"),
        ],
    );
    assert!(answer.contains("to revisit by 2026-12-20"), "{answer}");
    // On a deferred item that holds a date, `none` still conflicts.
    match try_verb(
        &kernel,
        Verb::Sink,
        DEFER,
        &[
            ("item", &a),
            ("revisit_by", "2027-01-01"),
            ("if_revisit_by", "none"),
        ],
    ) {
        Err(Error::Conflict(text)) => assert!(text.contains("holds 2026-12-20"), "{text}"),
        other => panic!("expected Conflict, got {other:?}"),
    }
}

/// The IRI of item number `n` on the default ledger.
fn item_iri(kernel: &ikigai_core::Kernel, n: u64) -> String {
    let rows: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &format!("SELECT ?i WHERE {{ GRAPH ?g {{ ?i <{NS}number> {n} }} }}"),
    ))
    .unwrap();
    rows["results"]["bindings"][0]["i"]["value"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Resume `iri` as an older host does: retract only `ledger:deferred`, leaving the revisit
/// date and condition behind.
fn resume_as_an_older_host(kernel: &ikigai_core::Kernel, iri: &str) {
    sink(
        kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "DELETE WHERE {{ GRAPH <urn:iki:ledger:graph:default> {{ <{iri}> <{NS}deferred> ?d }} }}"
            ),
        )],
    );
}

fn revisit_when(kernel: &ikigai_core::Kernel) -> String {
    select(
        kernel,
        &format!("SELECT ?c WHERE {{ GRAPH ?g {{ ?i <{NS}revisitWhen> ?c }} }}"),
    )
}

#[test]
fn a_fresh_deferral_clears_an_orphaned_revisit_condition() {
    // Each Sink arm of the defer resource: no date, a date, and a date with a compare-and-set.
    let arms: [&[(&str, &str)]; 3] = [
        &[],
        &[("revisit_by", "2027-01-05")],
        &[("revisit_by", "2027-01-05"), ("if_revisit_by", "none")],
    ];
    for extra in arms {
        let kernel = kernel();
        let a = append(&kernel, "Waiting on a child", &[]);
        sink(&kernel, DEFER, &[("item", &a)]);
        let child = child_of(&kernel, &a, "The child");
        declare(&kernel, &a, ONE_CHILD).unwrap();
        resume_as_an_older_host(&kernel, &item_iri(&kernel, 1));
        let mut args = vec![("item", a.as_str())];
        args.extend_from_slice(extra);
        sink(&kernel, DEFER, &args);
        sink(&kernel, "urn:iki:ledger:close", &[("item", &child)]);
        let stored = revisit_when(&kernel);
        assert!(
            !stored.contains(":condition:revisit:"),
            "{extra:?}: {stored}"
        );
        let leftover = select(
            &kernel,
            &format!("SELECT ?r WHERE {{ GRAPH ?g {{ ?c <{NS}requires> ?r }} FILTER(CONTAINS(STR(?c), \":condition:revisit:\")) }}"),
        );
        assert!(!leftover.contains(":requirement:"), "{extra:?}: {leftover}");
        assert_eq!(
            ok(&kernel, Verb::Exists, &met(&a), &[]).trim(),
            "false",
            "{extra:?}"
        );
        assert_eq!(counted(&kernel, "triggered"), "0", "{extra:?}");
        let face = source(&kernel, &revisit(&a), &[]);
        assert!(
            face.contains("revisit condition: none"),
            "{extra:?}: {face}"
        );
    }
}

#[test]
fn a_repeated_deferral_keeps_its_revisit_condition() {
    let kernel = kernel();
    let a = append(&kernel, "Waiting on a child", &[]);
    sink(&kernel, DEFER, &[("item", &a)]);
    let child = child_of(&kernel, &a, "The child");
    declare(&kernel, &a, ONE_CHILD).unwrap();
    sink(&kernel, DEFER, &[("item", &a)]);
    sink(
        &kernel,
        DEFER,
        &[("item", &a), ("revisit_by", "2027-01-05")],
    );
    sink(
        &kernel,
        DEFER,
        &[
            ("item", &a),
            ("revisit_by", "2027-02-01"),
            ("if_revisit_by", "2027-01-05"),
        ],
    );
    assert!(revisit_when(&kernel).contains(":condition:revisit:"));
    sink(&kernel, "urn:iki:ledger:close", &[("item", &child)]);
    assert_eq!(ok(&kernel, Verb::Exists, &met(&a), &[]).trim(), "true");
    assert_eq!(counted(&kernel, "triggered"), "1");
}

#[test]
fn the_revisit_json_ignores_leftovers_on_an_item_that_is_not_deferred() {
    let kernel = kernel();
    let a = append(&kernel, "Waiting on a child", &[]);
    sink(
        &kernel,
        DEFER,
        &[("item", &a), ("revisit_by", "2027-01-05")],
    );
    let child = child_of(&kernel, &a, "The child");
    declare(&kernel, &a, ONE_CHILD).unwrap();
    sink(&kernel, "urn:iki:ledger:close", &[("item", &child)]);
    resume_as_an_older_host(&kernel, &item_iri(&kernel, 1));
    let json: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        &revisit(&a),
        &[("as", "application/json")],
    ))
    .unwrap();
    assert_eq!(json["deferred"], false, "{json}");
    assert_eq!(json["condition"], serde_json::Value::Null, "{json}");
    assert_eq!(json["revisit_by"], serde_json::Value::Null, "{json}");
    assert_eq!(json["dates"], serde_json::json!([]), "{json}");
    let plain = source(&kernel, &revisit(&a), &[]);
    assert_eq!(
        plain,
        "#1 is not deferred, so it has no revisit date or condition\n"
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
    let a = append(&kernel, "A", &[]);
    sink(&kernel, DEFER, &[("item", &a)]);
    let (reader, writer) = (narrow(&["read"]), narrow(&["write"]));
    // The revisit resource: Source is read:, Sink and Delete are write:.
    try_as(&kernel, &reader, Verb::Source, &revisit(&a), &[]).unwrap();
    assert!(try_as(&kernel, &writer, Verb::Source, &revisit(&a), &[]).is_err());
    let date = [("content", "2026-12-20")];
    assert!(try_as(&kernel, &reader, Verb::Sink, &revisit(&a), &date).is_err());
    try_as(&kernel, &writer, Verb::Sink, &revisit(&a), &date).unwrap();
    assert!(try_as(&kernel, &reader, Verb::Delete, &revisit(&a), &[]).is_err());
    try_as(&kernel, &writer, Verb::Delete, &revisit(&a), &[]).unwrap();
    // The condition with when=revisit: Sink and Delete are write:, Source is read:.
    let declare = [("when", "revisit"), ("content", ONE_CHILD)];
    assert!(try_as(&kernel, &reader, Verb::Sink, &condition(&a), &declare).is_err());
    try_as(&kernel, &writer, Verb::Sink, &condition(&a), &declare).unwrap();
    let when = [("when", "revisit")];
    try_as(&kernel, &reader, Verb::Source, &condition(&a), &when).unwrap();
    assert!(try_as(&kernel, &writer, Verb::Source, &condition(&a), &when).is_err());
    // The met Exists is read:.
    try_as(&kernel, &reader, Verb::Exists, &met(&a), &[]).unwrap();
    assert!(try_as(&kernel, &writer, Verb::Exists, &met(&a), &[]).is_err());
    assert!(try_as(&kernel, &reader, Verb::Delete, &condition(&a), &when).is_err());
    try_as(&kernel, &writer, Verb::Delete, &condition(&a), &when).unwrap();
    // The new listing mode and its count are read:.
    for iri in [ITEMS, COUNT] {
        let args = [("deferred", "triggered")];
        try_as(&kernel, &reader, Verb::Source, iri, &args).unwrap();
        assert!(try_as(&kernel, &writer, Verb::Source, iri, &args).is_err());
    }
}
