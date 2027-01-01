//! **A declared close condition** (ledger #4825, step 1 of `docs/design/close-condition.md`).
//!
//! An item may say what done requires: requirements over item parties (the items linked to it,
//! optionally only those with a label) and principal parties (who acknowledge), each with the
//! evidence kinds every party's part must carry. `close reason=done` checks it inside its own
//! update and fails closed. These tests are grouped as the note's "Tests the build needs":
//! declaring, item parties, principal parties, close (with a forced race), the resource's faces,
//! the template, the doctor, grants and caching, and the upgrade from older releases.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use common::*;
use futures::executor::block_on;
use ikigai_core::{
    ArgRef, Capability, Endpoint, Error, Fallback, Invocation, Iri, Kernel, Representation,
    Request, Resolution, Result, Scope, Space, TraceEvent, Tracer, Verb,
};
use ikigai_ledger::condition::{self, shipped_evidence_kinds};
use ikigai_ledger::SpaceConfig;
use ikigai_store::DurableStore;

const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const CLOSE: &str = "urn:iki:ledger:close";
const ACK: &str = "urn:iki:ledger:acknowledgment";
const OWNER: &str = "urn:iki:host:gonk:client:owner";
const OTHER: &str = "urn:iki:host:gonk:client:other";
const PULL: &str = "https://github.com/acme/web/pull/14";
const RUN: &str = "https://github.com/acme/web/actions/runs/77";

fn config() -> SpaceConfig {
    SpaceConfig::default().evidence_kinds(shipped_evidence_kinds())
}

fn kernel_over_with(store: DurableStore, config: SpaceConfig) -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(config)) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
}

/// A kernel whose host registers the three shipped kinds.
fn host() -> Kernel {
    kernel_over_with(DurableStore::in_memory().unwrap(), config())
}

fn grant(verbs: &[&str]) -> Capability {
    let mut scopes: Vec<String> = verbs
        .iter()
        .map(|verb| format!("urn:cap:ledger:{verb}:default"))
        .collect();
    scopes.push(graph_read("default"));
    scopes.push(graph_write("default"));
    Capability::scoped(scopes)
}

fn principal(verbs: &[&str], who: &str) -> Capability {
    grant(verbs).with_principal(who).unwrap()
}

/// The worker grant, as a door mints it for one client.
fn worker(who: &str) -> Capability {
    principal(&["read", "claim", "comment"], who)
}

fn condition_iri(number: &str) -> String {
    format!("urn:iki:ledger:item:{number}:condition")
}

fn declare(kernel: &Kernel, number: &str, turtle: &str) -> String {
    sink(kernel, &condition_iri(number), &[("content", turtle)])
}

fn try_declare(kernel: &Kernel, number: &str, turtle: &str) -> std::result::Result<String, Error> {
    try_verb(
        kernel,
        Verb::Sink,
        &condition_iri(number),
        &[("content", turtle)],
    )
}

fn link(kernel: &Kernel, child: &str, parent: &str, kind: &str) {
    sink(
        kernel,
        "urn:iki:ledger:link",
        &[("item", child), ("content", parent), ("type", kind)],
    );
}

fn label(kernel: &Kernel, item: &str, name: &str) {
    sink(
        kernel,
        "urn:iki:ledger:label",
        &[("item", item), ("content", name)],
    );
}

fn close_with(kernel: &Kernel, item: &str, evidence: &str) -> String {
    sink(kernel, CLOSE, &[("item", item), ("evidence", evidence)])
}

fn status(kernel: &Kernel, number: &str) -> String {
    source(kernel, &format!("urn:iki:ledger:item:{number}"), &[])
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

fn met(kernel: &Kernel, number: &str) -> String {
    ok(
        kernel,
        Verb::Exists,
        &format!("urn:iki:ledger:item:{number}:condition:use:close:met"),
        &[],
    )
}

fn stuck(kernel: &Kernel, number: &str) -> String {
    ok(
        kernel,
        Verb::Exists,
        &format!("urn:iki:ledger:item:{number}:condition:use:close:stuck"),
        &[],
    )
}

fn close_document(kernel: &Kernel, number: &str) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(&source(
        kernel,
        &condition_iri(number),
        &[("as", "application/json")],
    ))
    .unwrap()["close"]
        .clone()
}

fn count(kernel: &Kernel, query: &str) -> usize {
    let answer: serde_json::Value = serde_json::from_str(&select(kernel, query)).unwrap();
    answer["results"]["bindings"].as_array().unwrap().len()
}

/// Every quad of the default ledger's graph, sorted: what "nothing was written" compares.
fn graph(kernel: &Kernel) -> Vec<String> {
    let answer: serde_json::Value = serde_json::from_str(&select(
        kernel,
        "SELECT ?s ?p ?o WHERE { GRAPH <urn:iki:ledger:graph:default> { ?s ?p ?o } }",
    ))
    .unwrap();
    let mut rows: Vec<String> = answer["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            format!(
                "{} {} {}",
                row["s"]["value"], row["p"]["value"], row["o"]["value"]
            )
        })
        .collect();
    rows.sort();
    rows
}

const ONE_CHILD: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
[] a ledger:Condition ;
   ledger:requires [ rdfs:label "each child is done" ; ledger:partyLink ledger:parent ] ."#;

/// The release case: #1 a contract change, #2 #3 #4 its pin moves (children labeled pin-move),
/// and the library's owner signs off.
const RELEASE: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ;
   ledger:overridable true ;
   ledger:requires [
       rdfs:label "each dependent repository moves its pin" ;
       ledger:partyLink ledger:parent ;
       ledger:partyLabel "pin-move" ;
       ledger:minParties 3 ;
       ledger:evidenceKind kind:github-pull, kind:github-actions-run
   ] , [
       rdfs:label "the library's owner signs off" ;
       ledger:partyPrincipal <urn:iki:host:gonk:client:owner>
   ] ."#;

fn release(kernel: &Kernel) {
    for title in [
        "Change the shared contract",
        "Move web's pin",
        "Move cli's pin",
        "Move docs' pin",
    ] {
        append(kernel, title, &[]);
    }
    for child in ["#2", "#3", "#4"] {
        link(kernel, child, "#1", "parent");
        label(kernel, child, "pin-move");
    }
    declare(kernel, "1", RELEASE);
}

// ------------------------------------------------------------------------ declaring

/// The corpus both the ledger and `ikigai-shacl` judge, with `ledger:ConditionShape` and the
/// shapes beside it out of the published vocabulary. `true` is "accepted".
fn corpus() -> Vec<(&'static str, String, bool)> {
    let wrap = |requirement: &str| {
        format!(
            "@prefix ledger: <{NS}> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
             <urn:test:c> a ledger:Condition ; ledger:requires <urn:test:r> .\n<urn:test:r> {requirement} ."
        )
    };
    vec![
        ("an item party", wrap("rdfs:label \"x\" ; ledger:partyLink ledger:parent"), true),
        ("a principal party", wrap("rdfs:label \"x\" ; ledger:partyPrincipal <urn:p:a>"), true),
        (
            "a label filter and a minimum",
            wrap("rdfs:label \"x\" ; ledger:partyLink ledger:blocks ; ledger:partyLabel \"pin-move\" ; ledger:minParties 2"),
            true,
        ),
        (
            "kinds",
            wrap("rdfs:label \"x\" ; ledger:partyLink ledger:related ; ledger:evidenceKind <urn:iki:ledger:evidence-kind:name:github-pull>"),
            true,
        ),
        ("no label", wrap("ledger:partyLink ledger:parent"), false),
        ("two labels", wrap("rdfs:label \"x\", \"y\" ; ledger:partyLink ledger:parent"), false),
        ("a blank label", wrap("rdfs:label \"  \" ; ledger:partyLink ledger:parent"), false),
        (
            "both kinds of party",
            wrap("rdfs:label \"x\" ; ledger:partyLink ledger:parent ; ledger:partyPrincipal <urn:p:a>"),
            false,
        ),
        ("another link", wrap("rdfs:label \"x\" ; ledger:partyLink ledger:about"), false),
        (
            "a label without a link",
            wrap("rdfs:label \"x\" ; ledger:partyPrincipal <urn:p:a> ; ledger:partyLabel \"y\""),
            false,
        ),
        (
            "a label outside the grammar",
            wrap("rdfs:label \"x\" ; ledger:partyLink ledger:parent ; ledger:partyLabel \"two words\""),
            false,
        ),
        ("a zero minimum", wrap("rdfs:label \"x\" ; ledger:partyLink ledger:parent ; ledger:minParties 0"), false),
        (
            "a minimum beside principals",
            wrap("rdfs:label \"x\" ; ledger:partyPrincipal <urn:p:a> ; ledger:minParties 1"),
            false,
        ),
        ("a literal kind", wrap("rdfs:label \"x\" ; ledger:partyLink ledger:parent ; ledger:evidenceKind \"pull\""), false),
        ("a literal principal", wrap("rdfs:label \"x\" ; ledger:partyPrincipal \"alice\""), false),
        (
            "overridable not a boolean",
            format!(
                "@prefix ledger: <{NS}> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
                 <urn:test:c> a ledger:Condition ; ledger:overridable \"no\" ; ledger:requires <urn:test:r> .\n\
                 <urn:test:r> rdfs:label \"x\" ; ledger:partyLink ledger:parent ."
            ),
            false,
        ),
        (
            "no requirement",
            format!("@prefix ledger: <{NS}> .\n<urn:test:c> a ledger:Condition ."),
            false,
        ),
    ]
}

/// ★ The declaration's rules exist twice, as `ledger:ConditionShape` and in Rust; this holds
/// them together over one corpus.
#[test]
fn the_ledger_and_the_published_shape_agree_on_every_declaration() {
    for (name, turtle, accepted) in corpus() {
        let ledger = condition::parse_declaration(&turtle);
        assert_eq!(ledger.is_ok(), accepted, "the ledger on {name}: {ledger:?}");
        let shacl = ikigai_shacl::validate_outcome(&turtle, ikigai_ledger::VOCABULARY_TTL)
            .unwrap_or_else(|e| panic!("the validator could not judge {name}: {e}"));
        assert_eq!(
            shacl.conforms, accepted,
            "ikigai-shacl on {name}: {shacl:?}"
        );
    }
    // The one rule the subset cannot say: a requirement with neither kind of party.
    let neither = "@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .\n\
                   @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
                   <urn:test:c> a ledger:Condition ; ledger:requires <urn:test:r> .\n\
                   <urn:test:r> rdfs:label \"x\" .";
    assert_eq!(
        condition::parse_declaration(neither).unwrap_err(),
        "requirement 1 has neither ledger:partyLink nor ledger:partyPrincipal; give one. \
         Nothing was written."
    );
}

/// What the declaring Sink answers for each refusing case of [`corpus`], exactly: one sentence
/// that names the requirement, the term and what it accepts, on the argument `content`.
const CORPUS_REFUSALS: &[(&str, &str)] = &[
    (
        "no label",
        "requirement 1 has no rdfs:label; give its name in words. Nothing was written.",
    ),
    (
        "two labels",
        "requirement 1 has 2 rdfs:label values; give one. Nothing was written.",
    ),
    (
        "a blank label",
        "requirement 1's rdfs:label must be a plain string of at least one character; give its \
         name in words. Nothing was written.",
    ),
    (
        "both kinds of party",
        "requirement 1 has both ledger:partyLink and ledger:partyPrincipal; give one. Nothing \
         was written.",
    ),
    (
        "another link",
        "requirement 1's ledger:partyLink is <https://ikigai-rs.dev/ns/ledger#about>; it accepts \
         ledger:parent, ledger:related or ledger:blocks. Nothing was written.",
    ),
    (
        "a label without a link",
        "requirement 1 has ledger:partyLabel without ledger:partyLink; a label only narrows \
         linked items, so give the link or drop the label. Nothing was written.",
    ),
    (
        "a label outside the grammar",
        "requirement 1's ledger:partyLabel must be one label: a plain string of the letters A-Z \
         a-z 0-9 and `.` `_` `:` `-`. Nothing was written.",
    ),
    (
        "a zero minimum",
        "requirement 1's ledger:minParties must be one positive integer, such as 3. Nothing was \
         written.",
    ),
    (
        "a minimum beside principals",
        "requirement 1 has ledger:minParties beside ledger:partyPrincipal; every listed principal \
         is needed, so give no minimum. Nothing was written.",
    ),
    (
        "a literal kind",
        "requirement 1's ledger:evidenceKind must be an IRI, such as \
         urn:iki:ledger:evidence-kind:name:github-pull. Nothing was written.",
    ),
    (
        "a literal principal",
        "requirement 1's ledger:partyPrincipal must be a principal's IRI, not a literal or a \
         blank node. Nothing was written.",
    ),
    (
        "overridable not a boolean",
        "ledger:overridable takes one xsd:boolean, true or false, and defaults to true. Nothing \
         was written.",
    ),
    (
        "no requirement",
        "the condition has no requirement; give at least one with ledger:requires. Nothing was \
         written.",
    ),
];

/// ★ Each refusing case of the corpus, through the declaring Sink: its sentence, exactly, on
/// `content`, with nothing written.
#[test]
fn each_refused_declaration_answers_its_own_sentence() {
    let kernel = host();
    append(&kernel, "Contract", &[]);
    let before = graph(&kernel);
    let mut pinned = 0;
    for (name, turtle, accepted) in corpus() {
        if accepted {
            continue;
        }
        let expected = CORPUS_REFUSALS
            .iter()
            .find(|(case, _)| *case == name)
            .map(|(_, sentence)| *sentence)
            .unwrap_or_else(|| panic!("no pinned sentence for the corpus case {name}"));
        match try_declare(&kernel, "1", &turtle) {
            Err(Error::InvalidArgument { name: arg, detail }) => {
                assert_eq!(arg, "content", "{name}");
                assert_eq!(detail, expected, "{name}");
            }
            other => panic!("{name}: {other:?}"),
        }
        pinned += 1;
    }
    assert_eq!(pinned, CORPUS_REFUSALS.len());
    assert_eq!(
        graph(&kernel),
        before,
        "a refused declaration wrote something"
    );
}

/// ★ The six declaration refusals the corpus cannot carry (the validator cannot judge text
/// that is not Turtle, and finds nothing to check without exactly one condition), and the
/// host's refusal of a principal in the `urn:cap:principal:` form, each through
/// the declaring Sink: its sentence, exactly, on `content`, with nothing written (ledger #4825,
/// the second review of PR 175; `src/condition.rs`, `parse_declaration`).
#[test]
fn each_declaration_outside_the_corpus_answers_its_own_sentence() {
    let head = format!(
        "@prefix ledger: <{NS}> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n"
    );
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "not Turtle",
            "this is not Turtle".to_string(),
            "the content is not Turtle a close condition can be read from (Parser error at line 1 between columns 1 and 5: this is not a valid \
             subject or graph name); send one \
             ledger:Condition with its ledger:requires. Nothing was written.",
        ),
        (
            "no Condition",
            format!("{head}<urn:test:r> rdfs:label \"x\" ; ledger:partyLink ledger:parent ."),
            "the content declares no ledger:Condition; give one node of that type with its \
             ledger:requires. Nothing was written.",
        ),
        (
            "more than one Condition",
            format!(
                "{head}<urn:test:a> a ledger:Condition ; ledger:requires <urn:test:r> .\n\
                 <urn:test:b> a ledger:Condition ; ledger:requires <urn:test:r> .\n\
                 <urn:test:r> rdfs:label \"x\" ; ledger:partyLink ledger:parent ."
            ),
            "the content declares 2 ledger:Condition nodes; an item has one close condition, so \
             give one. Nothing was written.",
        ),
        (
            "a literal requirement",
            format!("{head}<urn:test:c> a ledger:Condition ; ledger:requires \"x\" ."),
            "requirement 1 is a literal; ledger:requires takes a requirement node with its \
             rdfs:label and its parties. Nothing was written.",
        ),
        (
            "more than one partyLink",
            format!(
                "{head}<urn:test:c> a ledger:Condition ; ledger:requires <urn:test:r> .\n\
                 <urn:test:r> rdfs:label \"x\" ; ledger:partyLink ledger:parent, ledger:blocks ."
            ),
            "requirement 1 has 2 ledger:partyLink values; give one of ledger:parent, \
             ledger:related or ledger:blocks. Nothing was written.",
        ),
        (
            "more than one partyLabel",
            format!(
                "{head}<urn:test:c> a ledger:Condition ; ledger:requires <urn:test:r> .\n\
                 <urn:test:r> rdfs:label \"x\" ; ledger:partyLink ledger:parent ; \
                 ledger:partyLabel \"a\", \"b\" ."
            ),
            "requirement 1 has 2 ledger:partyLabel values; give one. Nothing was written.",
        ),
        // And the host's check (`check_for_host`): a principal party given in the capability
        // scope form, which no acknowledgment's committer can ever be.
        (
            "a principal in the capability scope form",
            format!(
                "{head}<urn:test:c> a ledger:Condition ; ledger:requires <urn:test:r> .\n\
                 <urn:test:r> rdfs:label \"x\" ; \
                 ledger:partyPrincipal <urn:cap:principal:urn:iki:host:gonk:client:owner> ."
            ),
            "requirement 1's party urn:cap:principal:urn:iki:host:gonk:client:owner is a \
             capability scope, not a principal; give the principal's own IRI, \
             urn:iki:host:gonk:client:owner. Nothing was written.",
        ),
    ];
    let kernel = host();
    append(&kernel, "Contract", &[]);
    let before = graph(&kernel);
    for (name, turtle, expected) in cases {
        match try_declare(&kernel, "1", &turtle) {
            Err(Error::InvalidArgument { name: arg, detail }) => {
                assert_eq!(arg, "content", "{name}");
                assert_eq!(detail, expected, "{name}");
            }
            other => panic!("{name}: {other:?}"),
        }
    }
    assert_eq!(
        graph(&kernel),
        before,
        "a refused declaration wrote something"
    );
}

#[test]
fn a_declaration_is_refused_in_words_with_nothing_written() {
    let kernel = host();
    append(&kernel, "Contract", &[]);
    let before = graph(&kernel);
    let both = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
[] a ledger:Condition ; ledger:requires [ rdfs:label "x" ; ledger:partyLink ledger:parent ; ledger:partyPrincipal <urn:p:a> ] ."#;
    match try_declare(&kernel, "1", both) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "content");
            assert_eq!(
                detail,
                "requirement 1 has both ledger:partyLink and ledger:partyPrincipal; give one. \
                 Nothing was written."
            );
        }
        other => panic!("{other:?}"),
    }
    let jenkins = RELEASE.replace("kind:github-actions-run", "kind:jenkins-run");
    match try_declare(&kernel, "1", &jenkins) {
        Err(Error::InvalidArgument { detail, .. }) => assert_eq!(
            detail,
            "requirement 1 names the evidence kind urn:iki:ledger:evidence-kind:name:jenkins-run, \
             which this host does not register; it registers github-pull, github-commit and \
             github-actions-run. Nothing was written."
        ),
        other => panic!("{other:?}"),
    }
    // A host that registers no kinds refuses every kind, and says it registers none.
    let bare = kernel_over_with(DurableStore::in_memory().unwrap(), SpaceConfig::default());
    append(&bare, "Contract", &[]);
    match try_declare(&bare, "1", RELEASE) {
        Err(Error::InvalidArgument { detail, .. }) => {
            assert!(
                detail.ends_with("it registers no evidence kinds. Nothing was written."),
                "{detail}"
            )
        }
        other => panic!("{other:?}"),
    }
    let scope = RELEASE.replace(
        "<urn:iki:host:gonk:client:owner>",
        "<urn:cap:principal:urn:iki:host:gonk:client:owner>",
    );
    match try_declare(&kernel, "1", &scope) {
        Err(Error::InvalidArgument { detail, .. }) => assert_eq!(
            detail,
            "requirement 2's party urn:cap:principal:urn:iki:host:gonk:client:owner is a \
             capability scope, not a principal; give the principal's own IRI, \
             urn:iki:host:gonk:client:owner. Nothing was written."
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        graph(&kernel),
        before,
        "a refused declaration wrote something"
    );
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?s WHERE {{ GRAPH ?g {{ ?s <{NS}readyWhen> ?o }} }}")
        ),
        0
    );
}

#[test]
fn declaring_names_the_risk_records_an_edit_and_replacing_mints_new_requirements() {
    let kernel = host();
    append(&kernel, "Contract", &[]);
    let answer = declare(&kernel, "1", ONE_CHILD);
    assert!(
        answer.starts_with(
            "declared a close condition on #1 with 1 requirement (urn:iki:ledger:default:item:"
        ),
        "{answer}"
    );
    assert!(
        answer.ends_with(
            "); a host older than 0.27.6 writing this ledger will close it without checking\n"
        ),
        "{answer}"
    );
    let requirements = |kernel: &Kernel| {
        let answer: serde_json::Value = serde_json::from_str(&select(
            kernel,
            &format!("SELECT ?r WHERE {{ GRAPH ?g {{ ?c <{NS}requires> ?r }} }}"),
        ))
        .unwrap();
        answer["results"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["r"]["value"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let first = requirements(&kernel);
    assert_eq!(first.len(), 1);
    assert!(first[0].ends_with(":requirement:1"), "{first:?}");
    declare(&kernel, "1", ONE_CHILD);
    let second = requirements(&kernel);
    assert_eq!(second.len(), 1, "the old declaration is gone");
    assert_ne!(first, second, "a replacement mints new requirement IRIs");
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?c WHERE {{ GRAPH ?g {{ ?c a <{NS}Condition> }} }}")
        ),
        1
    );
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?e WHERE {{ GRAPH ?g {{ ?e <{NS}editKind> \"condition\" }} }}")
        ),
        2
    );
    assert_eq!(
        delete(&kernel, &condition_iri("1"), &[]),
        "removed the close condition from #1; its acknowledgments stay as comments\n"
    );
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?e WHERE {{ GRAPH ?g {{ ?e <{NS}editKind> \"uncondition\" }} }}")
        ),
        1
    );
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?s WHERE {{ GRAPH ?g {{ ?s <{NS}requires> ?o }} }}")
        ),
        0
    );
    match try_verb(&kernel, Verb::Delete, &condition_iri("1"), &[]) {
        Err(Error::NotFound(why)) => assert_eq!(
            why,
            "#1 has no close condition, so there is nothing to remove; nothing was written."
        ),
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------------- item parties

#[test]
fn item_parties_by_parent_related_both_ways_and_blocks() {
    let kernel = host();
    for title in ["Governed", "Child", "Related from", "Related to", "Blocker"] {
        append(&kernel, title, &[]);
    }
    link(&kernel, "#2", "#1", "parent");
    link(&kernel, "#3", "#1", "related");
    link(&kernel, "#1", "#4", "related");
    link(&kernel, "#5", "#1", "blocks");
    let turtle = |link: &str| {
        format!(
            "@prefix ledger: <{NS}> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             [] a ledger:Condition ; ledger:requires [ rdfs:label \"x\" ; ledger:partyLink ledger:{link} ] ."
        )
    };
    for (kind, open) in [
        ("parent", vec!["#2"]),
        ("related", vec!["#3", "#4"]),
        ("blocks", vec!["#5"]),
    ] {
        declare(&kernel, "1", &turtle(kind));
        let face = source(&kernel, &condition_iri("1"), &[]);
        for party in &open {
            assert!(face.contains(&format!("  {party} ")), "{kind}: {face}");
        }
        assert!(
            face.contains(&format!(
                "0 of {} {} done",
                open.len(),
                if open.len() == 1 { "party" } else { "parties" }
            )),
            "{kind}: {face}"
        );
        assert_eq!(met(&kernel, "1"), "false\n");
    }
}

#[test]
fn a_label_filters_parties_and_a_party_filed_later_joins() {
    let kernel = host();
    release(&kernel);
    append(&kernel, "Not a pin move", &[]);
    link(&kernel, "#5", "#1", "parent");
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        !face.contains("#5"),
        "an unlabeled child is not a party: {face}"
    );
    assert!(face.contains("0 of 3 parties done"), "{face}");
    // A fourth repository's item, filed after the declaration, joins the set.
    append(&kernel, "Move api's pin", &[]);
    link(&kernel, "#6", "#1", "parent");
    label(&kernel, "#6", "pin-move");
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(face.contains("0 of 4 parties done"), "{face}");
    assert!(
        face.contains("  #6 Move api's pin: open (waiting)."),
        "{face}"
    );
}

#[test]
fn the_standing_close_is_the_latest_and_a_reopen_or_wontfix_stops_a_party_counting() {
    let kernel = host();
    append(&kernel, "Governed", &[]);
    append(&kernel, "Child", &[]);
    link(&kernel, "#2", "#1", "parent");
    let turtle = format!(
        "@prefix ledger: <{NS}> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix kind: <urn:iki:ledger:evidence-kind:name:> .\n\
         [] a ledger:Condition ; ledger:requires [ rdfs:label \"the child lands\" ; \
         ledger:partyLink ledger:parent ; ledger:evidenceKind kind:github-pull ] ."
    );
    declare(&kernel, "1", &turtle);
    close_with(&kernel, "#2", PULL);
    assert_eq!(met(&kernel, "1"), "true\n");
    sink(&kernel, "urn:iki:ledger:reopen", &[("item", "#2")]);
    assert_eq!(
        met(&kernel, "1"),
        "false\n",
        "a reopened party stops counting"
    );
    sink(&kernel, CLOSE, &[("item", "#2")]);
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains("  #2 Child: closed done, but without a pull request (needs a person)."),
        "close, reopen and close without evidence does not count: {face}"
    );
    sink(&kernel, "urn:iki:ledger:reopen", &[("item", "#2")]);
    sink(&kernel, CLOSE, &[("item", "#2"), ("reason", "wontfix")]);
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains("  #2 Child: closed wontfix, not done (needs a person)."),
        "{face}"
    );
}

#[test]
fn a_minimum_holds_against_an_empty_and_a_short_set() {
    let kernel = host();
    append(&kernel, "Governed", &[]);
    declare(&kernel, "1", ONE_CHILD);
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains(
            "requirement 1, each child is done: not met; 0 of 0 parties done, at least 1 needed (needs a person)."
        ),
        "an empty set does not hold vacuously: {face}"
    );
    let three = ONE_CHILD.replace(
        "ledger:partyLink ledger:parent",
        "ledger:partyLink ledger:parent ; ledger:minParties 3",
    );
    declare(&kernel, "1", &three);
    append(&kernel, "Child", &[]);
    link(&kernel, "#2", "#1", "parent");
    sink(&kernel, CLOSE, &[("item", "#2")]);
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains("not met; 1 of 1 party done, at least 3 needed (needs a person)."),
        "{face}"
    );
    assert_eq!(met(&kernel, "1"), "false\n");
}

// ---------------------------------------------------------------- principal parties

fn ack(
    kernel: &Kernel,
    who: &Capability,
    args: &[(&str, &str)],
) -> std::result::Result<String, Error> {
    let mut all = vec![("item", "#1")];
    all.extend_from_slice(args);
    try_as(kernel, who, Verb::Sink, ACK, &all)
}

const SIGN_OFF: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ;
   ledger:requires [ rdfs:label "each child is done" ; ledger:partyLink ledger:parent ] ,
                   [ rdfs:label "the library's owner signs off" ;
                     ledger:partyPrincipal <urn:iki:host:gonk:client:owner> ;
                     ledger:evidenceKind kind:github-pull, kind:github-actions-run ] ."#;

fn signed(kernel: &Kernel) {
    append(kernel, "Contract", &[]);
    declare(kernel, "1", SIGN_OFF);
}

#[test]
fn an_acknowledgment_counts_for_its_committer_and_kinds_join_across_acknowledgments() {
    let kernel = host();
    signed(&kernel);
    let owner = worker(OWNER);
    assert_eq!(
        ack(&kernel, &owner, &[("requirement", "2"), ("evidence", PULL)]).unwrap(),
        "acknowledged #1 for \"the library's owner signs off\" as urn:iki:host:gonk:client:owner: still missing a CI run\n"
    );
    assert_eq!(
        ack(&kernel, &owner, &[("requirement", "2"), ("evidence", RUN), ("content", "Green on main.")]).unwrap(),
        "acknowledged #1 for \"the library's owner signs off\" as urn:iki:host:gonk:client:owner: nothing more is needed from this party\n"
    );
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains("requirement 2, the library's owner signs off: met; 1 of 1 party done."),
        "{face}"
    );
    assert!(
        face.contains("  urn:iki:host:gonk:client:owner: acknowledged at "),
        "{face}"
    );
    // The acknowledgment is a comment, on every face a comment is on.
    let detail = source(&kernel, "urn:iki:ledger:item:1", &[]);
    assert!(detail.contains("Green on main."), "{detail}");
}

#[test]
fn author_names_nobody_an_acknowledgment_counts_for() {
    let kernel = host();
    signed(&kernel);
    // Root holds every grant but no principal: refused, since the record could not say who.
    match ack(&kernel, &Capability::root(), &[("requirement", "2")]) {
        Err(Error::Denied(why)) => assert_eq!(
            why.to_string(),
            "this capability carries no principal, so an acknowledgment could not say who made \
             it; nothing was written."
        ),
        other => panic!("{other:?}"),
    }
    // A delegate writing for the owner counts for the delegate, who is not listed.
    match ack(
        &kernel,
        &worker(OTHER),
        &[("requirement", "2"), ("author", OWNER)],
    ) {
        Err(Error::Denied(why)) => assert_eq!(
            why.to_string(),
            "#1's requirement \"the library's owner signs off\" lists \
             urn:iki:host:gonk:client:owner as its party, not urn:iki:host:gonk:client:other, so \
             the acknowledgment was not recorded."
        ),
        other => panic!("{other:?}"),
    }
    match ack(&kernel, &worker(OWNER), &[("requirement", "1")]) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "requirement");
            assert_eq!(
                detail,
                "#1's requirement \"each child is done\" is met by closing each party item done \
                 with its evidence, not by an acknowledgment; nothing was written."
            );
        }
        other => panic!("{other:?}"),
    }
    match ack(&kernel, &worker(OWNER), &[("requirement", "3")]) {
        Err(Error::InvalidArgument { detail, .. }) => assert_eq!(
            detail,
            "#1's close condition has requirements 1 and 2, not 3; nothing was written."
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?a WHERE {{ GRAPH ?g {{ ?a a <{NS}Acknowledgment> }} }}")
        ),
        0
    );
}

#[test]
fn only_the_maker_withdraws_and_a_replaced_declaration_stops_counting() {
    let kernel = host();
    signed(&kernel);
    let owner = worker(OWNER);
    ack(
        &kernel,
        &owner,
        &[("requirement", "2"), ("evidence", &format!("{PULL} {RUN}"))],
    )
    .unwrap();
    let made: serde_json::Value = serde_json::from_str(&select(
        &kernel,
        &format!("SELECT ?a WHERE {{ GRAPH ?g {{ ?a a <{NS}Acknowledgment> }} }}"),
    ))
    .unwrap();
    let made = made["results"]["bindings"][0]["a"]["value"]
        .as_str()
        .unwrap()
        .to_string();
    match ack(&kernel, &worker(OTHER), &[("withdraw", &made)]) {
        Err(Error::Denied(why)) => assert_eq!(
            why.to_string(),
            format!(
                "{made} was made by urn:iki:host:gonk:client:owner, and only its maker may \
                 withdraw it; nothing was written."
            )
        ),
        other => panic!("{other:?}"),
    }
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains("the library's owner signs off: met"),
        "{face}"
    );
    assert_eq!(
        ack(&kernel, &owner, &[("withdraw", &made)]).unwrap(),
        format!(
            "withdrew {made} on #1 for \"the library's owner signs off\" as \
             urn:iki:host:gonk:client:owner: this party has not acknowledged\n"
        )
    );
    ack(
        &kernel,
        &owner,
        &[("requirement", "2"), ("evidence", &format!("{PULL} {RUN}"))],
    )
    .unwrap();
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains("the library's owner signs off: met"),
        "{face}"
    );
    // Declared again: the old acknowledgments stay as comments and count for nothing.
    declare(&kernel, "1", SIGN_OFF);
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains("  urn:iki:host:gonk:client:owner: has not acknowledged (waiting)."),
        "{face}"
    );
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?a WHERE {{ GRAPH ?g {{ ?a a <{NS}Acknowledgment> }} }}")
        ),
        2
    );
}

#[test]
fn an_acknowledgment_replays_under_key_and_idempotency_key_and_is_fenced_by_epoch() {
    let kernel = host();
    signed(&kernel);
    let owner = worker(OWNER);
    let first = ack(
        &kernel,
        &owner,
        &[("requirement", "2"), ("key", "sign-off")],
    )
    .unwrap();
    let again = ack(
        &kernel,
        &owner,
        &[("requirement", "2"), ("key", "sign-off")],
    )
    .unwrap();
    assert!(first.starts_with("acknowledged #1"), "{first}");
    assert!(
        again.starts_with("commented on #1 ("),
        "a taken key answers the first: {again}"
    );
    let token = ack(
        &kernel,
        &owner,
        &[("requirement", "2"), ("idempotency-key", "t-1")],
    )
    .unwrap();
    let replayed = ack(
        &kernel,
        &owner,
        &[("requirement", "2"), ("idempotency-key", "t-1")],
    )
    .unwrap();
    assert_eq!(token, replayed);
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?a WHERE {{ GRAPH ?g {{ ?a a <{NS}Acknowledgment> }} }}")
        ),
        2
    );
    // Fenced to a claim that is not current: refused, nothing written.
    assert!(matches!(
        ack(&kernel, &owner, &[("requirement", "2"), ("epoch", "9")]),
        Err(Error::Conflict(_))
    ));
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?a WHERE {{ GRAPH ?g {{ ?a a <{NS}Acknowledgment> }} }}")
        ),
        2
    );
}

// ---------------------------------------------------------------------------- close

#[test]
fn a_close_is_refused_naming_each_missing_part_and_writes_nothing() {
    let kernel = host();
    release(&kernel);
    close_with(&kernel, "#2", &format!("{PULL} {RUN}"));
    close_with(&kernel, "#4", PULL);
    let before = graph(&kernel);
    match try_verb(&kernel, Verb::Sink, CLOSE, &[("item", "#1")]) {
        Err(Error::Conflict(why)) => assert_eq!(
            why,
            "#1 was not closed: its close condition is not met. Each dependent repository moves \
             its pin: #3 is open; #4 is closed done without a CI run. The library's owner signs \
             off: urn:iki:host:gonk:client:owner has not acknowledged. Nothing was written. Read \
             urn:iki:ledger:item:1:condition for what is missing, or send the close again with \
             override= and the reason."
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(graph(&kernel), before, "a refused close wrote something");
    assert!(
        status(&kernel, "1").contains("open"),
        "{}",
        status(&kernel, "1")
    );
}

#[test]
fn a_condition_that_holds_lets_the_close_through_and_other_reasons_close_freely() {
    let kernel = host();
    release(&kernel);
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.starts_with("#1: close condition is waiting; 0 of 2 requirements met."),
        "{face}"
    );
    // wontfix is not governed.
    append(&kernel, "Another", &[]);
    declare(&kernel, "5", ONE_CHILD);
    assert!(
        sink(&kernel, CLOSE, &[("item", "#5"), ("reason", "wontfix")]).starts_with("closed #5")
    );
    for child in ["#2", "#3", "#4"] {
        close_with(&kernel, child, &format!("{PULL} {RUN}"));
    }
    ack(&kernel, &worker(OWNER), &[("requirement", "2")]).unwrap();
    assert_eq!(met(&kernel, "1"), "true\n");
    assert_eq!(
        sink(&kernel, CLOSE, &[("item", "#1")]),
        "closed #1 (done)\n"
    );
    // A close of a closed item joins its evidence without a check.
    sink(&kernel, "urn:iki:ledger:reopen", &[("item", "#3")]);
    let answer = close_with(&kernel, "#1", "https://github.com/acme/lib/pull/88");
    assert!(answer.contains("it was already closed"), "{answer}");
}

#[test]
fn an_override_records_its_three_facts_and_is_refused_where_it_means_nothing() {
    let kernel = host();
    release(&kernel);
    match try_verb(
        &kernel,
        Verb::Sink,
        CLOSE,
        &[("item", "#1"), ("override", "  ")],
    ) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "override");
            assert_eq!(
                detail,
                "override= needs a reason in words, which the close records; nothing was written."
            );
        }
        other => panic!("{other:?}"),
    }
    let answer = sink(
        &kernel,
        CLOSE,
        &[
            ("item", "#1"),
            ("override", "cli is retired, its pin will not move"),
        ],
    );
    assert!(
        answer.starts_with(
            "closed #1 (done), overriding its close condition: 4 parties had not done their part ("
        ),
        "{answer}"
    );
    assert!(
        answer.ends_with(". Reason: cli is retired, its pin will not move\n"),
        "{answer}"
    );
    for local in ["overrodeCondition", "overrideReason"] {
        assert_eq!(
            count(
                &kernel,
                &format!("SELECT ?e WHERE {{ GRAPH ?g {{ ?e <{NS}{local}> ?o }} }}")
            ),
            1,
            "{local}"
        );
    }
    assert_eq!(
        count(
            &kernel,
            &format!("SELECT ?o WHERE {{ GRAPH ?g {{ ?e <{NS}overrodeMissing> ?o }} }}")
        ),
        4
    );
    // The history names the override and its reason in words.
    let history = source(&kernel, "urn:iki:ledger:item:1:history", &[]);
    assert!(
        history.contains(
            "done, overriding its close condition: cli is retired, its pin will not move"
        ),
        "{history}"
    );
    // The doctor does not report an override.
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    assert!(!doctor.contains("condition-closed-unmet  "), "{doctor}");

    // Not overridable: refused, naming the only ways out.
    let kernel = host();
    append(&kernel, "Governed", &[]);
    declare(
        &kernel,
        "1",
        &ONE_CHILD.replace(
            "[] a ledger:Condition ;",
            "[] a ledger:Condition ; ledger:overridable false ;",
        ),
    );
    match try_verb(
        &kernel,
        Verb::Sink,
        CLOSE,
        &[("item", "#1"), ("override", "because")],
    ) {
        Err(Error::Conflict(why)) => assert_eq!(
            why,
            "#1 was not closed: its close condition is not met, and it does not allow an \
             override. Each child is done: it has 0 parties and needs at least 1. Nothing was \
             written. Wait for the missing parts, or remove the condition under the write grant."
        ),
        other => panic!("{other:?}"),
    }
    // Met: nothing to override.
    append(&kernel, "Child", &[]);
    link(&kernel, "#2", "#1", "parent");
    sink(&kernel, CLOSE, &[("item", "#2")]);
    match try_verb(
        &kernel,
        Verb::Sink,
        CLOSE,
        &[("item", "#1"), ("override", "because")],
    ) {
        Err(Error::InvalidArgument { detail, .. }) => assert_eq!(
            detail,
            "#1's close condition is met, so there is nothing to override; send the close \
             without override=. Nothing was written."
        ),
        other => panic!("{other:?}"),
    }
}

/// Holds the next update to the live graph until a request has run first: the close's read
/// has happened, and a party is reopened before its update lands.
struct Interleave {
    inner: Arc<dyn Space>,
    kernel: Arc<OnceLock<Kernel>>,
    armed: Arc<Mutex<Option<Request>>>,
    fired: Arc<AtomicUsize>,
}

struct BeforeUpdate {
    inner: Arc<dyn Endpoint>,
    kernel: Arc<OnceLock<Kernel>>,
    armed: Arc<Mutex<Option<Request>>>,
    fired: Arc<AtomicUsize>,
}

impl Space for Interleave {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let (kernel, armed, fired) = (
            Arc::clone(&self.kernel),
            Arc::clone(&self.armed),
            Arc::clone(&self.fired),
        );
        self.inner
            .resolve(request, scope)
            .map_endpoint(move |inner| {
                Arc::new(BeforeUpdate {
                    inner,
                    kernel,
                    armed,
                    fired,
                }) as Arc<dyn Endpoint>
            })
    }
}

#[async_trait]
impl Endpoint for BeforeUpdate {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let closing = inv.request.target.as_str() == "urn:iki:store:graph-update"
            && inv
                .inline_str("content")
                .map(|u| {
                    ((u.contains("ledger:closeWhen") || u.contains("ledger:readyWhen"))
                        && u.contains("ledger:status"))
                        || u.contains(&format!("<{NS}acknowledges>"))
                })
                .unwrap_or(false);
        if closing {
            let first = self.armed.lock().unwrap().take();
            if let Some(first) = first {
                self.fired.fetch_add(1, Ordering::SeqCst);
                let kernel = self.kernel.get().expect("the kernel is set");
                kernel.issue(first, &Capability::root()).await?;
            }
        }
        self.inner.invoke(inv).await
    }

    fn name(&self) -> &str {
        self.inner.name()
    }

    fn describe(&self) -> ikigai_core::Description {
        self.inner.describe()
    }
}

/// ★ **The update decides, not the read before it.** A party reopened between the close's read
/// and its update makes the update find a missing row, so it writes nothing, and the close is
/// refused from a fresh read.
#[test]
fn a_party_reopened_between_the_read_and_the_update_leaves_nothing_written() {
    let cell = Arc::new(OnceLock::new());
    let armed = Arc::new(Mutex::new(None));
    let fired = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(Interleave {
            inner: store,
            kernel: Arc::clone(&cell),
            armed: Arc::clone(&armed),
            fired: Arc::clone(&fired),
        }) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(config())) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default()));
    assert!(cell.set(kernel).is_ok());
    let kernel = cell.get().unwrap();
    append(kernel, "Governed", &[]);
    append(kernel, "Child", &[]);
    link(kernel, "#2", "#1", "parent");
    declare(kernel, "1", ONE_CHILD);
    sink(kernel, CLOSE, &[("item", "#2")]);
    assert_eq!(met(kernel, "1"), "true\n");
    let before_events = count(
        kernel,
        &format!("SELECT ?e WHERE {{ GRAPH ?g {{ ?e a <{NS}StatusEvent> }} }}"),
    );
    *armed.lock().unwrap() = Some(
        Request::new(Verb::Sink, Iri::parse("urn:iki:ledger:reopen").unwrap())
            .with_arg("item", ArgRef::Inline(b"#2".to_vec())),
    );
    match try_verb(kernel, Verb::Sink, CLOSE, &[("item", "#1")]) {
        Err(Error::Conflict(why)) => assert_eq!(
            why,
            "#1 was not closed: its close condition is not met. Each child is done: #2 is open. \
             Nothing was written. Read urn:iki:ledger:item:1:condition for what is missing, or \
             send the close again with override= and the reason."
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        fired.load(Ordering::SeqCst),
        1,
        "the reopen ran inside the close"
    );
    assert!(
        status(kernel, "1").contains("open"),
        "{}",
        status(kernel, "1")
    );
    // Only the reopen's own event is new: the close wrote none.
    assert_eq!(
        count(
            kernel,
            &format!("SELECT ?e WHERE {{ GRAPH ?g {{ ?e a <{NS}StatusEvent> }} }}")
        ),
        before_events + 1
    );
}

type Racing = (
    Arc<OnceLock<Kernel>>,
    Arc<Mutex<Option<Request>>>,
    Arc<AtomicUsize>,
);

/// A kernel whose next close update first runs the armed request.
fn racing() -> Racing {
    let cell = Arc::new(OnceLock::new());
    let armed = Arc::new(Mutex::new(None));
    let fired = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(Interleave {
            inner: store,
            kernel: Arc::clone(&cell),
            armed: Arc::clone(&armed),
            fired: Arc::clone(&fired),
        }) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(config())) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default()));
    assert!(cell.set(kernel).is_ok());
    (cell, armed, fired)
}

/// ★ **A list read before the update is checked whole inside it** (ledger #4825, the first
/// review of PR 175). The close names its parties in `VALUES` lists it reads first, so the
/// store copies only them; a child linked between that read and the update is in no list, and
/// the template's last branch finds it, so the update writes nothing and the close is refused
/// from a fresh read that names it.
#[test]
fn a_party_linked_between_the_read_and_the_update_leaves_nothing_written() {
    let (cell, armed, fired) = racing();
    let kernel = cell.get().unwrap();
    append(kernel, "Governed", &[]);
    append(kernel, "Child", &[]);
    append(kernel, "Late child", &[]);
    link(kernel, "#2", "#1", "parent");
    declare(kernel, "1", ONE_CHILD);
    sink(kernel, CLOSE, &[("item", "#2")]);
    assert_eq!(met(kernel, "1"), "true\n");
    *armed.lock().unwrap() = Some(
        Request::new(Verb::Sink, Iri::parse("urn:iki:ledger:link").unwrap())
            .with_arg("item", ArgRef::Inline(b"#3".to_vec()))
            .with_arg("content", ArgRef::Inline(b"#1".to_vec()))
            .with_arg("type", ArgRef::Inline(b"parent".to_vec())),
    );
    match try_verb(kernel, Verb::Sink, CLOSE, &[("item", "#1")]) {
        Err(Error::Conflict(why)) => assert_eq!(
            why,
            "#1 was not closed: its close condition is not met. Each child is done: #3 is open. \
             Nothing was written. Read urn:iki:ledger:item:1:condition for what is missing, or \
             send the close again with override= and the reason."
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        fired.load(Ordering::SeqCst),
        1,
        "the link ran inside the close"
    );
    assert!(
        status(kernel, "1").contains("open"),
        "{}",
        status(kernel, "1")
    );
}

/// The same for an acknowledgment withdrawn between the read and the update: the withdrawal is
/// in no list, the last branch finds it, and the close is refused naming the principal.
#[test]
fn a_withdrawal_between_the_read_and_the_update_leaves_nothing_written() {
    let (cell, armed, fired) = racing();
    let kernel = cell.get().unwrap();
    append(kernel, "Contract", &[]);
    declare(
        kernel,
        "1",
        &format!(
            "@prefix ledger: <{NS}> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             [] a ledger:Condition ; ledger:requires [ rdfs:label \"the owner signs off\" ; \
             ledger:partyPrincipal <{OWNER}> ] ."
        ),
    );
    let owner = worker(OWNER);
    ack(kernel, &owner, &[("requirement", "1")]).unwrap();
    assert_eq!(met(kernel, "1"), "true\n");
    let made: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &format!("SELECT ?a WHERE {{ GRAPH ?g {{ ?a a <{NS}Acknowledgment> }} }}"),
    ))
    .unwrap();
    let made = made["results"]["bindings"][0]["a"]["value"]
        .as_str()
        .unwrap()
        .to_string();
    // The withdrawal must be its maker's, so the armed request carries the owner's grant: it is
    // issued under root by the interleaving store, which the principal check refuses, so it is
    // written here as the acknowledgment Sink writes it.
    *armed.lock().unwrap() = Some(
        Request::new(Verb::Sink, Iri::parse("urn:iki:store:update").unwrap()).with_arg(
            "content",
            ArgRef::Inline(
                format!(
                    "INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ \
                     <urn:iki:ledger:default:comment:withdrawn-in-flight> \
                     a <{NS}Comment> ; <{NS}withdraws> <{made}> ; <{NS}committer> <{OWNER}> }} }}"
                )
                .into_bytes(),
            ),
        ),
    );
    match try_verb(kernel, Verb::Sink, CLOSE, &[("item", "#1")]) {
        Err(Error::Conflict(why)) => assert!(
            why.starts_with(
                "#1 was not closed: its close condition is not met. The owner signs off:"
            ),
            "{why}"
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        fired.load(Ordering::SeqCst),
        1,
        "the withdrawal ran inside the close"
    );
    assert!(
        status(kernel, "1").contains("open"),
        "{}",
        status(kernel, "1")
    );
}

/// ★ Every refusal of the acknowledgment Sink, the close's `override=`, `when=` and the met
/// resource's `{use}`, pinned exactly: each one sentence naming what is missing and what to do.
#[test]
fn each_condition_refusal_is_pinned_exactly() {
    let kernel = host();
    append(&kernel, "Contract", &[]);
    let owner = worker(OWNER);
    // No condition: nothing to acknowledge, and nothing to override.
    match ack(&kernel, &owner, &[("requirement", "1")]) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "item");
            assert_eq!(
                detail,
                "#1 has no close condition, so there is nothing to acknowledge; nothing was \
                 written."
            );
        }
        other => panic!("{other:?}"),
    }
    match try_verb(
        &kernel,
        Verb::Sink,
        CLOSE,
        &[("item", "#1"), ("override", "shipping anyway")],
    ) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "override");
            assert_eq!(
                detail,
                "#1's close is not checked against a close condition (it has none, it is \
                 already closed, or the reason is not done), so there is nothing to override; \
                 send the close without override=. Nothing was written."
            );
        }
        other => panic!("{other:?}"),
    }
    // `when=` and `{use}` that name no condition, and the ready condition on the met resource.
    match try_verb(
        &kernel,
        Verb::Sink,
        &condition_iri("1"),
        &[("content", ONE_CHILD), ("when", "soon")],
    ) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "when");
            assert_eq!(
                detail,
                "`soon` is not a condition's use; send when=close, when=ready or when=revisit. Nothing was written."
            );
        }
        other => panic!("{other:?}"),
    }
    match try_verb(
        &kernel,
        Verb::Exists,
        "urn:iki:ledger:item:1:condition:use:soon:met",
        &[],
    ) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "use");
            assert_eq!(
                detail,
                "`soon` is not a condition's use; ask about close, ready or revisit."
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        ok(
            &kernel,
            Verb::Exists,
            "urn:iki:ledger:item:1:condition:use:ready:met",
            &[]
        ),
        "false\n"
    );
    // A party that is no principal's IRI: a wildcard.
    match try_declare(
        &kernel,
        "1",
        &SIGN_OFF.replace(
            "<urn:iki:host:gonk:client:owner>",
            "<urn:iki:host:gonk:client:*>",
        ),
    ) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "content");
            assert_eq!(
                detail,
                "requirement 2's party urn:iki:host:gonk:client:* is not a principal's IRI; give \
                 the IRI a capability carries as its principal. Nothing was written."
            );
        }
        other => panic!("{other:?}"),
    }
    // A withdrawal of something that is not an acknowledgment, and of one since replaced.
    declare(&kernel, "1", SIGN_OFF);
    match ack(
        &kernel,
        &owner,
        &[("withdraw", "urn:iki:ledger:default:comment:nothing")],
    ) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "withdraw");
            assert_eq!(
                detail,
                "urn:iki:ledger:default:comment:nothing is not an acknowledgment on #1; nothing \
                 was written."
            );
        }
        other => panic!("{other:?}"),
    }
    ack(&kernel, &owner, &[("requirement", "2")]).unwrap();
    let made: serde_json::Value = serde_json::from_str(&select(
        &kernel,
        &format!("SELECT ?a WHERE {{ GRAPH ?g {{ ?a a <{NS}Acknowledgment> }} }}"),
    ))
    .unwrap();
    let made = made["results"]["bindings"][0]["a"]["value"]
        .as_str()
        .unwrap()
        .to_string();
    declare(&kernel, "1", SIGN_OFF);
    match ack(&kernel, &owner, &[("withdraw", &made)]) {
        Err(Error::InvalidArgument { name, detail }) => {
            assert_eq!(name, "withdraw");
            assert_eq!(
                detail,
                format!(
                    "{made} acknowledges a requirement of a declaration since replaced, so it \
                     already counts for nothing; nothing was written."
                )
            );
        }
        other => panic!("{other:?}"),
    }
}

/// ★ A declaration replaced while an acknowledgment is in flight: the acknowledgment's write
/// finds its requirement gone, writes nothing, and says so.
#[test]
fn an_acknowledgment_in_flight_over_a_redeclaration_is_refused_in_words() {
    let (cell, armed, fired) = racing();
    let kernel = cell.get().unwrap();
    append(kernel, "Contract", &[]);
    declare(kernel, "1", SIGN_OFF);
    *armed.lock().unwrap() = Some(
        Request::new(Verb::Sink, Iri::parse(condition_iri("1")).unwrap())
            .with_arg("content", ArgRef::Inline(SIGN_OFF.as_bytes().to_vec())),
    );
    match ack(kernel, &worker(OWNER), &[("requirement", "2")]) {
        Err(Error::Conflict(why)) => assert_eq!(
            why,
            "#1's close condition was declared again while this acknowledgment was in flight, \
             so it was not recorded; read urn:iki:ledger:item:1:condition and acknowledge the \
             requirement it has now."
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        fired.load(Ordering::SeqCst),
        1,
        "the declare ran inside the acknowledgment"
    );
    assert_eq!(
        count(
            kernel,
            &format!("SELECT ?a WHERE {{ GRAPH ?g {{ ?a a <{NS}Acknowledgment> }} }}")
        ),
        0
    );
}

// ------------------------------------------------------------------- the resource

/// A face with its minted IRIs named: the condition `{C}`, items `{I1}`..`{I4}` and the
/// standing closes `{S2}`, `{S4}`, longest first so no IRI is cut inside another.
fn named(face: &str, names: &[(&str, String)]) -> String {
    let mut names = names.to_vec();
    names.sort_by_key(|(_, iri)| std::cmp::Reverse(iri.len()));
    let mut out = face.to_string();
    for (name, iri) in names {
        out = out.replace(&iri, name);
    }
    out
}

const JSON_FACE: &str = r##"{
  "close": {
    "iri": "{C}",
    "met": false,
    "missing": [
      {
        "class": "waiting",
        "kind": null,
        "party": "{I3}",
        "requirement": "{C}:requirement:1",
        "why": "open"
      },
      {
        "class": "needs-a-person",
        "kind": "urn:iki:ledger:evidence-kind:name:github-actions-run",
        "party": "{I4}",
        "requirement": "{C}:requirement:1",
        "why": "evidence missing"
      },
      {
        "class": "waiting",
        "kind": null,
        "party": "urn:iki:host:gonk:client:owner",
        "requirement": "{C}:requirement:2",
        "why": "not acknowledged"
      }
    ],
    "overridable": true,
    "requirements": [
      {
        "evidence_kinds": [
          "urn:iki:ledger:evidence-kind:name:github-actions-run",
          "urn:iki:ledger:evidence-kind:name:github-pull"
        ],
        "iri": "{C}:requirement:1",
        "label": "each dependent repository moves its pin",
        "link": "parent",
        "met": false,
        "min_parties": 3,
        "number": 1,
        "parties": [
          {
            "by": [
              "{S2}"
            ],
            "display": "#2",
            "missing_kinds": [],
            "party": "{I2}",
            "status": "done"
          },
          {
            "by": [],
            "display": "#3",
            "missing_kinds": [],
            "party": "{I3}",
            "status": "open"
          },
          {
            "by": [
              "{S4}"
            ],
            "display": "#4",
            "missing_kinds": [
              "urn:iki:ledger:evidence-kind:name:github-actions-run"
            ],
            "party": "{I4}",
            "status": "evidence-missing"
          }
        ],
        "party_label": "pin-move"
      },
      {
        "evidence_kinds": [],
        "iri": "{C}:requirement:2",
        "label": "the library's owner signs off",
        "link": null,
        "met": false,
        "min_parties": null,
        "number": 2,
        "parties": [
          {
            "by": [],
            "display": "urn:iki:host:gonk:client:owner",
            "missing_kinds": [],
            "party": "urn:iki:host:gonk:client:owner",
            "status": "not-acknowledged"
          }
        ],
        "party_label": null
      }
    ],
    "state": "waiting"
  },
  "item": {
    "display": "#1",
    "iri": "{I1}",
    "number": 1
  },
  "ledger": "default",
  "ready": null,
  "schema": 1
}"##;

const TURTLE_FACE: &str = r##"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix sig: <https://ikigai-rs.dev/ns/sign#> .
@prefix prov: <http://www.w3.org/ns/prov#> .
@prefix dcterms: <http://purl.org/dc/terms/> .
<{C}:missing:1> a ledger:Missing ;
	ledger:missingClass "waiting" ;
	ledger:party <{I3}> ;
	ledger:requirement <{C}:requirement:1> ;
	ledger:why "open" .
<{C}:missing:2> a ledger:Missing ;
	ledger:evidenceKind <urn:iki:ledger:evidence-kind:name:github-actions-run> ;
	ledger:missingClass "needs-a-person" ;
	ledger:party <{I4}> ;
	ledger:requirement <{C}:requirement:1> ;
	ledger:why "evidence missing" .
<{C}:missing:3> a ledger:Missing ;
	ledger:missingClass "waiting" ;
	ledger:party <urn:iki:host:gonk:client:owner> ;
	ledger:requirement <{C}:requirement:2> ;
	ledger:why "not acknowledged" .
<{C}:requirement:1> a ledger:Requirement ;
	<http://www.w3.org/2000/01/rdf-schema#label> "each dependent repository moves its pin" ;
	ledger:evidenceKind <urn:iki:ledger:evidence-kind:name:github-actions-run> , <urn:iki:ledger:evidence-kind:name:github-pull> ;
	ledger:minParties 3 ;
	ledger:partyLabel "pin-move" ;
	ledger:partyLink ledger:parent .
<{C}:requirement:2> a ledger:Requirement ;
	<http://www.w3.org/2000/01/rdf-schema#label> "the library's owner signs off" ;
	ledger:partyPrincipal <urn:iki:host:gonk:client:owner> .
<{C}> a ledger:Condition ;
	ledger:conditionState "waiting" ;
	ledger:overridable true ;
	ledger:requires <{C}:requirement:1> , <{C}:requirement:2> .
"##;

const NO_CONDITION_JSON_FACE: &str = r##"{
  "close": null,
  "item": {
    "display": "#2",
    "iri": "{I2}",
    "number": 2
  },
  "ledger": "default",
  "ready": null,
  "schema": 1
}"##;

#[test]
fn the_resource_faces_byte_for_byte() {
    let kernel = host();
    release(&kernel);
    close_with(&kernel, "#2", &format!("{PULL} {RUN}"));
    close_with(&kernel, "#4", PULL);
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert_eq!(
        face,
        "#1: close condition is waiting; 0 of 2 requirements met. No ready condition.\n\
         requirement 1, each dependent repository moves its pin: not met; 1 of 3 parties done.\n\
         \x20 #2 Move web's pin: done, with a pull request and a CI run.\n\
         \x20 #3 Move cli's pin: open (waiting).\n\
         \x20 #4 Move docs' pin: closed done, but without a CI run (needs a person).\n\
         requirement 2, the library's owner signs off: not met; 0 of 1 party done.\n\
         \x20 urn:iki:host:gonk:client:owner: has not acknowledged (waiting).\n"
    );
    // ★ The JSON and Turtle faces byte for byte, with only the minted IRIs named.
    let json_text = source(&kernel, &condition_iri("1"), &[("as", "application/json")]);
    let json: serde_json::Value = serde_json::from_str(&json_text).unwrap();
    let iri = |value: &serde_json::Value| value.as_str().unwrap().to_string();
    let parties = &json["close"]["requirements"][0]["parties"];
    let names = [
        ("{C}", iri(&json["close"]["iri"])),
        ("{I1}", iri(&json["item"]["iri"])),
        ("{I2}", iri(&parties[0]["party"])),
        ("{I3}", iri(&parties[1]["party"])),
        ("{I4}", iri(&parties[2]["party"])),
        ("{S2}", iri(&parties[0]["by"][0])),
        ("{S4}", iri(&parties[2]["by"][0])),
    ];
    assert_eq!(named(&json_text, &names), JSON_FACE);
    let turtle = source(&kernel, &condition_iri("1"), &[("as", "text/turtle")]);
    assert_eq!(named(&turtle, &names), TURTLE_FACE);
    assert!(
        !turtle.contains("_:"),
        "skolemized, no blank nodes: {turtle}"
    );
    // An item without a condition: `close` is null in JSON, and its Turtle face is empty.
    assert_eq!(
        named(
            &source(&kernel, &condition_iri("2"), &[("as", "application/json")]),
            &names
        ),
        NO_CONDITION_JSON_FACE
    );
    assert_eq!(
        source(&kernel, &condition_iri("2"), &[("as", "text/turtle")]),
        ""
    );
    // The item's detail gains one labeled line; its JSON says whether it is met.
    let detail = source(&kernel, "urn:iki:ledger:item:1", &[]);
    assert!(
        detail.contains(
            "close condition: not met, 0 of 2 requirements; see urn:iki:ledger:item:1:condition\n"
        ),
        "{detail}"
    );
    let item: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        "urn:iki:ledger:item:1",
        &[("as", "application/json")],
    ))
    .unwrap();
    assert_eq!(item["conditions"]["close"]["met"], false);
    assert_eq!(item["conditions"]["ready"], serde_json::Value::Null);
    // And an item without one.
    assert_eq!(
        source(&kernel, &condition_iri("2"), &[]),
        "#2: no close condition. No ready condition.\n"
    );
    assert_eq!(stuck(&kernel, "2"), "false\n");
    assert_eq!(stuck(&kernel, "99"), "false\n");
    assert_eq!(met(&kernel, "2"), "false\n");
    assert_eq!(met(&kernel, "99"), "false\n");
    assert_eq!(
        ok(
            &kernel,
            Verb::Exists,
            "urn:iki:ledger:item:1:condition:use:ready:met",
            &[]
        ),
        "false\n"
    );
}

#[test]
fn an_evidence_kind_is_a_resource_and_a_host_registers_it() {
    let kernel = host();
    assert_eq!(
        source(
            &kernel,
            "urn:iki:ledger:evidence-kind:name:github-actions-run",
            &[]
        ),
        "urn:iki:ledger:evidence-kind:name:github-actions-run: a CI run, an evidence IRI \
         matching ^https://github\\.com/[^/]+/[^/]+/actions/runs/[0-9]+(/job/[0-9]+)?$\n"
    );
    let reader = grant(&["read"]);
    assert_eq!(
        try_as(
            &kernel,
            &reader,
            Verb::Exists,
            "urn:iki:ledger:evidence-kind:name:github-pull",
            &[]
        )
        .unwrap(),
        "true\n"
    );
    let bare = kernel_over_with(DurableStore::in_memory().unwrap(), SpaceConfig::default());
    assert_eq!(
        ok(
            &bare,
            Verb::Exists,
            "urn:iki:ledger:evidence-kind:name:github-pull",
            &[]
        ),
        "false\n",
        "the shipped kinds are offered, not registered"
    );
}

// ---------------------------------------------------------------------------- grants

#[test]
fn each_action_takes_its_published_grant_and_no_more() {
    let kernel = host();
    signed(&kernel);
    append(&kernel, "Child", &[]);
    let reader = grant(&["read"]);
    let commenter = principal(&["read", "comment"], OWNER);
    let closer = principal(&["read", "close"], OTHER);
    let writer = principal(&["read", "write"], OTHER);
    // Each denial, exactly: the kernel's pre-check for the declared `write:`, and the
    // endpoint's own sentence where the declaration is the ledger family.
    let refused = |r: std::result::Result<String, Error>| -> String {
        match r {
            Err(Error::Denied(why)) => why.to_string(),
            other => panic!("not denied: {other:?}"),
        }
    };
    let needs_write = "capability does not grant `urn:cap:ledger:write:*` (declared by \
                       `urn:iki:ledger:item:1:condition`; any grant under \
                       `urn:cap:ledger:write:` satisfies it)";
    let needs_comment = "this capability holds neither `urn:cap:ledger:comment:default` nor \
                         `urn:cap:ledger:write:default`, and this resource takes either. A \
                         ledger grant names exactly one ledger, and a grant for another verb (a \
                         worker's claim and comment, say) does not reach this one";
    let needs_close = "this capability holds neither `urn:cap:ledger:close:default` nor \
                       `urn:cap:ledger:write:default`, and this resource takes either. A ledger \
                       grant names exactly one ledger, and a grant for another verb (a worker's \
                       claim and comment, say) does not reach this one";
    // Read: read: only.
    assert!(try_as(&kernel, &reader, Verb::Source, &condition_iri("1"), &[]).is_ok());
    assert!(try_as(
        &kernel,
        &reader,
        Verb::Exists,
        "urn:iki:ledger:item:1:condition:use:close:met",
        &[]
    )
    .is_ok());
    // Declare and remove: write: only. The worker cannot excuse itself.
    for cap in [&reader, &commenter, &closer, &worker(OWNER)] {
        assert_eq!(
            refused(try_as(
                &kernel,
                cap,
                Verb::Sink,
                &condition_iri("1"),
                &[("content", SIGN_OFF)]
            )),
            needs_write
        );
        assert_eq!(
            refused(try_as(&kernel, cap, Verb::Delete, &condition_iri("1"), &[])),
            needs_write
        );
    }
    assert!(try_as(
        &kernel,
        &writer,
        Verb::Sink,
        &condition_iri("1"),
        &[("content", SIGN_OFF)]
    )
    .is_ok());
    // Acknowledge: comment: (or write:); not read: or close: alone.
    assert_eq!(
        refused(ack(
            &kernel,
            &principal(&["read"], OWNER),
            &[("requirement", "2")]
        )),
        needs_comment
    );
    assert_eq!(
        refused(ack(
            &kernel,
            &principal(&["read", "close"], OWNER),
            &[("requirement", "2")]
        )),
        needs_comment
    );
    assert!(ack(&kernel, &commenter, &[("requirement", "2")]).is_ok());
    // Close over it: close: with override=; the worker cannot.
    assert_eq!(
        refused(try_as(
            &kernel,
            &worker(OWNER),
            Verb::Sink,
            CLOSE,
            &[("item", "#1"), ("override", "x")]
        )),
        needs_close
    );
    assert!(try_as(
        &kernel,
        &closer,
        Verb::Sink,
        CLOSE,
        &[("item", "#1"), ("override", "the child is moot")]
    )
    .is_ok());
}

// -------------------------------------------------------------------------- caching

#[derive(Default)]
struct Trace(Mutex<Vec<TraceEvent>>);
impl Tracer for Trace {
    fn record(&self, event: TraceEvent) {
        self.0.lock().unwrap().push(event);
    }
}

fn cached(kernel: &Kernel, iri: &str) -> bool {
    let trace = Arc::new(Trace::default());
    block_on(kernel.issue_traced(
        Request::new(Verb::Source, Iri::parse(iri).unwrap()),
        &Capability::root(),
        trace.clone(),
    ))
    .unwrap();
    let events = trace.0.lock().unwrap();
    events.len() == 1 && events[0].cache_hit
}

/// ★ A condition's reads add no dependency beyond the ledger graph's own thread: `next` and the
/// condition resource of one ledger stay cached while another ledger declares, acknowledges and
/// closes over a condition, and recompute after a write to their own ledger.
#[test]
fn next_and_the_condition_stay_cached_until_a_write_to_their_own_ledger() {
    let kernel = host();
    for ledger in ["alpha", "beta"] {
        sink(
            &kernel,
            &format!("urn:iki:ledger:{ledger}:append"),
            &[("content", "Governed")],
        );
        sink(
            &kernel,
            &format!("urn:iki:ledger:{ledger}:item:1:condition"),
            &[("content", ONE_CHILD)],
        );
    }
    let reads = [
        "urn:iki:ledger:alpha:next",
        "urn:iki:ledger:alpha:item:1:condition",
    ];
    for iri in reads {
        cached(&kernel, iri);
        assert!(cached(&kernel, iri), "{iri} is cached before any write");
    }
    // Reading the condition, its met assertion and the item's detail evaluates it, and cuts
    // nothing: `next` is still served from cache.
    source(&kernel, "urn:iki:ledger:alpha:item:1", &[]);
    ok(
        &kernel,
        Verb::Exists,
        "urn:iki:ledger:alpha:item:1:condition:use:close:met",
        &[],
    );
    for iri in reads {
        assert!(cached(&kernel, iri), "{iri} recomputed after reads alone");
    }
    // The condition is hung on its own graph's thread alone: another ledger's writes leave it.
    sink(
        &kernel,
        "urn:iki:ledger:beta:item:1:condition",
        &[("content", SIGN_OFF)],
    );
    sink(
        &kernel,
        "urn:iki:ledger:beta:close",
        &[("item", "1"), ("override", "elsewhere")],
    );
    assert!(
        cached(&kernel, "urn:iki:ledger:alpha:item:1:condition"),
        "the condition recomputed after a write to beta"
    );
    sink(
        &kernel,
        "urn:iki:ledger:alpha:append",
        &[("content", "Child")],
    );
    for iri in reads {
        assert!(
            !cached(&kernel, iri),
            "{iri} stayed cached after a write to alpha"
        );
    }
}

// --------------------------------------------------------------------- the template

/// A small deterministic generator, so the corpus is random and the test is not flaky.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

/// The endpoint's rows, read off its Turtle face's `ledger:Missing` nodes.
fn endpoint_rows(kernel: &Kernel) -> Vec<(String, String, String, String)> {
    let turtle = source(kernel, &condition_iri("1"), &[("as", "text/turtle")]);
    let store = oxigraph::store::Store::new().unwrap();
    store
        .load_from_slice(oxigraph::io::RdfFormat::Turtle, turtle.as_bytes())
        .unwrap();
    let mut rows = rows_of(&store, "");
    rows.sort();
    rows
}

fn rows_of(store: &oxigraph::store::Store, _graph: &str) -> Vec<(String, String, String, String)> {
    let query = format!(
        "SELECT ?r ?p ?w ?k WHERE {{ ?m a <{NS}Missing> ; <{NS}requirement> ?r ; <{NS}why> ?w . \
         OPTIONAL {{ ?m <{NS}party> ?p }} OPTIONAL {{ ?m <{NS}evidenceKind> ?k }} }}"
    );
    let mut out = Vec::new();
    // `Store::query` is deprecated in the oxigraph this test builds against, in favor of
    // `SparqlEvaluator`; this reads one local Turtle face and stays on the older, simpler call.
    #[allow(deprecated)]
    if let oxigraph::sparql::QueryResults::Solutions(solutions) =
        store.query(query.as_str()).unwrap()
    {
        for solution in solutions {
            let solution = solution.unwrap();
            let get = |name: &str| {
                solution
                    .get(name)
                    .map(|term| match term {
                        oxigraph::model::Term::NamedNode(n) => n.as_str().to_string(),
                        oxigraph::model::Term::Literal(l) => l.value().to_string(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default()
            };
            out.push((get("r"), get("p"), get("w"), get("k")));
        }
    }
    out
}

/// ★ The published `.rq`, filled by hand and run through `urn:iki:store:graph-select` under a
/// read grant, answers the same rows as the endpoint, over a randomized corpus.
#[test]
fn the_published_template_answers_the_rows_the_endpoint_answers() {
    for seed in 1..=6u64 {
        let mut rng = Lcg(seed);
        let kernel = host();
        let item = append_iri(&kernel, "Governed", &[]);
        let parties = 2 + rng.next(4);
        for n in 0..parties {
            let number = format!("#{}", n + 2);
            append(&kernel, &format!("Party {n}"), &[]);
            let kind = ["parent", "related", "blocks"][rng.next(3) as usize];
            if kind == "related" && rng.next(2) == 0 {
                link(&kernel, "#1", &number, kind);
            } else {
                link(&kernel, &number, "#1", kind);
            }
            if rng.next(2) == 0 {
                label(&kernel, &number, "pin-move");
            }
            match rng.next(4) {
                0 => {}
                1 => {
                    close_with(&kernel, &number, PULL);
                }
                2 => {
                    close_with(&kernel, &number, &format!("{PULL} {RUN}"));
                }
                _ => {
                    sink(&kernel, CLOSE, &[("item", &number), ("reason", "wontfix")]);
                }
            }
        }
        let link_of = ["parent", "related", "blocks"][rng.next(3) as usize];
        let label_of = if rng.next(2) == 0 {
            "ledger:partyLabel \"pin-move\" ;"
        } else {
            ""
        };
        let turtle = format!(
            "@prefix ledger: <{NS}> .\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             @prefix kind: <urn:iki:ledger:evidence-kind:name:> .\n\
             [] a ledger:Condition ; ledger:requires [ rdfs:label \"items\" ; ledger:partyLink ledger:{link_of} ; {label_of} \
             ledger:minParties {} ; ledger:evidenceKind kind:github-pull{} ] , \
             [ rdfs:label \"people\" ; ledger:partyPrincipal <{OWNER}>, <{OTHER}> ; ledger:evidenceKind kind:github-actions-run ] .",
            1 + rng.next(4),
            if rng.next(2) == 0 { ", kind:github-actions-run" } else { "" },
        );
        declare(&kernel, "1", &turtle);
        if rng.next(2) == 0 {
            ack(
                &kernel,
                &worker(OWNER),
                &[("requirement", "2"), ("evidence", RUN)],
            )
            .unwrap();
        }
        if rng.next(2) == 0 {
            ack(&kernel, &worker(OTHER), &[("requirement", "2")]).unwrap();
        }
        let reader = Capability::scoped([
            "urn:cap:store:read:graph:urn:iki:ledger:graph:default".to_string()
        ]);
        // The lists first, through the published lists.rq, as an auditor would.
        let listed = try_as(
            &kernel,
            &reader,
            Verb::Source,
            "urn:iki:store:graph-select",
            &[
                ("graph", "urn:iki:ledger:graph:default"),
                (
                    "query",
                    &condition::lists_query("urn:iki:ledger:graph:default", &item).unwrap(),
                ),
            ],
        )
        .unwrap();
        let listed: serde_json::Value = serde_json::from_str(&listed).unwrap();
        let mut lists = condition::Lists::default();
        for row in listed["results"]["bindings"].as_array().unwrap() {
            lists
                .push(
                    row["list"]["value"].as_str().unwrap(),
                    row["iri"]["value"].as_str().unwrap(),
                )
                .unwrap();
        }
        assert!(!lists.is_empty(), "seed {seed}");
        let query = condition::missing_query(
            "urn:iki:ledger:graph:default",
            &item,
            &shipped_evidence_kinds(),
            &lists,
        )
        .unwrap();
        let answer = try_as(
            &kernel,
            &reader,
            Verb::Source,
            "urn:iki:store:graph-select",
            &[("graph", "urn:iki:ledger:graph:default"), ("query", &query)],
        )
        .unwrap();
        let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
        let mut published: Vec<(String, String, String, String)> = answer["results"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let v = |name: &str| row[name]["value"].as_str().unwrap_or_default().to_string();
                (v("req"), v("party"), v("why"), v("kind"))
            })
            .collect();
        published.sort();
        published.dedup();
        assert_eq!(published, endpoint_rows(&kernel), "seed {seed}");
    }
}

/// The note's own examples, now run against the published `.rq` and a condition the ledger
/// itself stored.
#[test]
fn the_template_holds_the_notes_examples() {
    let kernel = host();
    release(&kernel);
    let rows = endpoint_rows(&kernel);
    assert!(rows.iter().any(|(_, _, why, _)| why == "open"), "{rows:?}");
    assert!(
        rows.iter().any(|(_, _, why, _)| why == "not acknowledged"),
        "{rows:?}"
    );
}

// ----------------------------------------------------------------------------- doctor

/// A close the way an older release writes it: status, reason and a status event, with no
/// check of the condition.
fn close_as_an_older_release(kernel: &Kernel, item: &str) {
    sink(
        kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "PREFIX ledger: <{NS}> \
                 DELETE {{ GRAPH <urn:iki:ledger:graph:default> {{ <{item}> ledger:status ?s }} }} \
                 INSERT {{ GRAPH <urn:iki:ledger:graph:default> {{ <{item}> ledger:status ledger:closed ; \
                   ledger:closedReason ledger:done . <{item}:status:old> a ledger:StatusEvent ; \
                   ledger:onItem <{item}> ; ledger:status ledger:closed ; ledger:eventSequence 99 }} }} \
                 WHERE {{ GRAPH <urn:iki:ledger:graph:default> {{ <{item}> ledger:status ?s }} }}"
            ),
        )],
    );
}

#[test]
fn the_doctor_names_each_condition_problem_with_its_remedy() {
    let kernel = host();
    let item = append_iri(&kernel, "Governed", &[]);
    declare(&kernel, "1", ONE_CHILD);
    close_as_an_older_release(&kernel, &item);
    // An unregistered kind and an empty requirement, written around the ledger.
    append(&kernel, "Other", &[]);
    declare(&kernel, "2", ONE_CHILD);
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "PREFIX ledger: <{NS}> INSERT {{ GRAPH <urn:iki:ledger:graph:default> {{ ?r ledger:evidenceKind <urn:iki:ledger:evidence-kind:name:jenkins-run> }} }} \
                 WHERE {{ GRAPH <urn:iki:ledger:graph:default> {{ ?i ledger:number 2 ; ledger:closeWhen ?c . ?c ledger:requires ?r }} }}"
            ),
        )],
    );
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    assert!(
        doctor.contains(
            "condition-closed-unmet #1 closed with its condition unmet: Each child is done: it has 0 parties and needs at least 1."
        ),
        "{doctor}"
    );
    assert!(
        doctor.contains(
            "remedy for condition-closed-unmet on #1: a writer older than 0.27.6 is the likely \
             cause: upgrade every host that writes this ledger, then reopen #1 (`sink \
             urn:iki:ledger:reopen item=1`) or record what is missing; see \
             urn:iki:ledger:item:1:condition"
        ),
        "{doctor}"
    );
    assert!(
        doctor.contains("condition-unknown-kind #2's close condition names the evidence kind urn:iki:ledger:evidence-kind:name:jenkins-run, which this host does not register, so it cannot be met as things stand"),
        "{doctor}"
    );
    assert!(
        doctor.contains("remedy for condition-unknown-kind on #2: register the kind"),
        "{doctor}"
    );
    assert!(
        doctor.contains("condition-empty #1's close requirement \"each child is done\" has no parties, so it does not hold"),
        "{doctor}"
    );
    assert!(
        doctor.contains("remedy for condition-empty on #1: link the party items to #1"),
        "{doctor}"
    );
    assert!(doctor.contains(
        "  condition-stuck #2's close condition cannot be met as things stand. Requirement \"each child is done\" has too few parties.\n"
    ), "{doctor}");
    assert!(
        doctor.contains("checked: orphaned, abandoned, lease-expired, unknown-state, two-states, awaiting-closed, awaiting-stale, question-stale, priority-duplicate, condition-closed-unmet, condition-unknown-kind, condition-empty, condition-stuck at "),
        "{doctor}"
    );
}

// ----------------------------------------------------------------- upgrade and downgrade

/// ★ A host on an older release ignores a condition and closes over it. Downgrade (an older
/// writer closes the item), then upgrade again: the condition is still there, and the doctor
/// lists what closed meanwhile.
#[test]
fn a_downgrade_and_a_reupgrade_keep_the_condition_and_the_doctor_lists_the_close() {
    let dir = std::env::temp_dir().join(format!("ledger-4825-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let item;
    {
        let kernel = kernel_over_with(DurableStore::open(&dir).unwrap(), config());
        item = append_iri(&kernel, "Governed", &[]);
        append(&kernel, "Child", &[]);
        link(&kernel, "#2", "#1", "parent");
        declare(&kernel, "1", ONE_CHILD);
    }
    {
        // The older writer: no condition check.
        let kernel = kernel_over_with(DurableStore::open(&dir).unwrap(), config());
        close_as_an_older_release(&kernel, &item);
    }
    let kernel = kernel_over_with(DurableStore::open(&dir).unwrap(), config());
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.starts_with("#1: close condition is waiting; 0 of 1 requirement met."),
        "{face}"
    );
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    assert!(
        doctor.contains("condition-closed-unmet #1 closed with its condition unmet: Each child is done: #2 is open."),
        "{doctor}"
    );
    drop(kernel);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A store written by an older release has no condition, and every face reads as before: no
/// condition line, no `conditions` in JSON, the doctor's old checks only. Registering kinds
/// changes none of it.
#[test]
fn a_store_written_by_an_older_release_reads_unchanged() {
    let load = |kernel: &Kernel| {
        ok(
            kernel,
            Verb::Sink,
            "urn:iki:store:load",
            &[
                ("content", include_str!("fixtures/ledger-0.26.3.nq")),
                ("format", "application/n-quads"),
            ],
        );
    };
    let with = host();
    let without = kernel_over_with(DurableStore::in_memory().unwrap(), SpaceConfig::default());
    load(&with);
    load(&without);
    let faces = [
        ("urn:iki:ledger:items", vec![]),
        ("urn:iki:ledger:items", vec![("as", "application/json")]),
        ("urn:iki:ledger:item:1", vec![]),
        ("urn:iki:ledger:item:1", vec![("as", "application/json")]),
        ("urn:iki:ledger:item:3", vec![]),
        ("urn:iki:ledger:item:3", vec![("as", "text/turtle")]),
        ("urn:iki:ledger:item:3:history", vec![]),
        ("urn:iki:ledger:next", vec![]),
    ];
    for (iri, args) in &faces {
        let a = source(&with, iri, args);
        let b = source(&without, iri, args);
        assert_eq!(a, b, "{iri} {args:?}");
        assert!(!a.contains("condition"), "{iri} {args:?}: {a}");
    }
    let doctor = source(&with, "urn:iki:ledger:doctor", &[]);
    assert!(
        doctor.contains("checked: orphaned, abandoned, lease-expired, unknown-state, two-states, awaiting-closed, awaiting-stale, question-stale, priority-duplicate at "),
        "{doctor}"
    );
    assert_eq!(
        source(&with, &condition_iri("3"), &[]),
        "#3: no close condition. No ready condition.\n"
    );
    // A close of an old item is exactly the close it was.
    assert_eq!(
        sink(&with, CLOSE, &[("item", "2")]),
        sink(&without, CLOSE, &[("item", "2")])
    );
}

/// ★ A store holding a ledger named `acknowledgment` refuses to start, in words, changing
/// nothing; the documented rename moves it, with its items, links, claims and sessions.
#[test]
fn a_ledger_named_acknowledgment_refuses_to_start_until_renamed() {
    let kernel = host();
    // An older release could file in a ledger by that name: write it as one would have.
    sink(
        &kernel,
        "urn:iki:ledger:legacy:append",
        &[("content", "Parent")],
    );
    sink(
        &kernel,
        "urn:iki:ledger:legacy:append",
        &[("content", "Child")],
    );
    sink(
        &kernel,
        "urn:iki:ledger:legacy:link",
        &[("item", "2"), ("content", "1"), ("type", "parent")],
    );
    sink(
        &kernel,
        "urn:iki:ledger:legacy:claim",
        &[("item", "2"), ("content", "lane-a"), ("lease", "10m")],
    );
    let rewrite = |from: &str, to: &str| {
        sink(
            &kernel,
            "urn:iki:store:update",
            &[(
                "content",
                &condition::RENAME_LEDGER_UPDATE
                    .replace("$FROM", from)
                    .replace("$TO", to),
            )],
        );
    };
    // A session summary in the ledger's session graph.
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            "INSERT DATA { GRAPH <urn:iki:ledger:graph:legacy:session> { \
             <urn:iki:ledger:legacy:session:s1> <https://ikigai-rs.dev/ns/ledger#sessionItem> <urn:iki:ledger:legacy:item:x> } }",
        )],
    );
    rewrite("legacy", "acknowledgment");
    let before = select(
        &kernel,
        "SELECT ?g ?s ?p ?o WHERE { GRAPH ?g { ?s ?p ?o } } ORDER BY ?g ?s ?p ?o",
    );
    match block_on(condition::preflight(&kernel)) {
        Err(Error::Conflict(why)) => assert_eq!(
            why,
            "the ledger \"acknowledgment\" has the name of the new acknowledgment resource \
             urn:iki:ledger:acknowledgment, so it cannot be served under that name. Rename it \
             before upgrading: see the release notes. Nothing was changed."
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        select(
            &kernel,
            "SELECT ?g ?s ?p ?o WHERE { GRAPH ?g { ?s ?p ?o } } ORDER BY ?g ?s ?p ?o"
        ),
        before,
        "the refusal changed something"
    );
    // Never served under the Sink's name: it is the acknowledgment resource.
    assert!(try_verb(
        &kernel,
        Verb::Source,
        "urn:iki:ledger:acknowledgment:items",
        &[]
    )
    .is_err());
    rewrite("acknowledgment", "acks-renamed");
    assert!(block_on(condition::preflight(&kernel)).is_ok());
    let listing = source(&kernel, "urn:iki:ledger:acks-renamed:items", &[]);
    assert!(
        listing.contains("Parent") && listing.contains("Child"),
        "{listing}"
    );
    let child = source(&kernel, "urn:iki:ledger:acks-renamed:item:2", &[]);
    assert!(child.contains("lane-a"), "the claim moved: {child}");
    // The link moved with it: the parent line names the parent under the new name.
    assert!(
        child.contains("\n  parent:   urn:iki:ledger:acks-renamed:item:"),
        "the link moved: {child}"
    );
    assert!(!child.contains("acknowledgment"), "{child}");
    assert_eq!(
        count(
            &kernel,
            "SELECT ?s WHERE { GRAPH <urn:iki:ledger:graph:acks-renamed:session> { ?s ?p <urn:iki:ledger:acks-renamed:item:x> } }"
        ),
        1,
        "the session summary moved"
    );
    assert_eq!(
        count(&kernel, "SELECT ?s WHERE { GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?s), \"ledger:acknowledgment:\") || CONTAINS(STR(?g), \"graph:acknowledgment\")) } }"),
        0
    );
}

/// ★ **What each new action declares, pinned** (the first review of PR 175): the kernel offers
/// and pre-checks by the declaration, so a lowered one (a Sink declaring only `read:`) would
/// over-offer in the manifold even while the endpoint's own check still denied. The
/// acknowledgment Sink takes `comment:` or `write:`, which a declaration can only say as the
/// ledger family, as the close and the comment Sinks do.
#[test]
fn each_new_action_declares_exactly_what_it_enforces() {
    let space = ikigai_ledger::space_with(config());
    let declared = |iri: &str| -> Vec<(String, Vec<String>)> {
        let Resolution::Hit(resolved) = space.resolve(
            &Request::new(Verb::Meta, Iri::parse(iri).unwrap()),
            &Scope::empty(),
        ) else {
            panic!("{iri} does not resolve");
        };
        resolved
            .endpoint
            .describe()
            .action_specs()
            .iter()
            .map(|spec| (format!("{:?}", spec.verb), spec.requires.clone()))
            .collect()
    };
    let scopes = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let write = scopes(&[
        "urn:cap:ledger:write:*",
        "urn:cap:store:read:graph:*",
        "urn:cap:store:write:graph:*",
    ]);
    assert_eq!(
        declared("urn:iki:ledger:item:1:condition"),
        vec![
            (
                "Source".to_string(),
                scopes(&["urn:cap:ledger:read:*", "urn:cap:store:read:graph:*"])
            ),
            ("Sink".to_string(), write.clone()),
            ("Delete".to_string(), write),
        ]
    );
    assert_eq!(
        declared("urn:iki:ledger:item:1:condition:use:close:met"),
        vec![(
            "Exists".to_string(),
            scopes(&["urn:cap:ledger:read:*", "urn:cap:store:read:graph:*"])
        )]
    );
    assert_eq!(
        declared("urn:iki:ledger:acknowledgment"),
        vec![(
            "Sink".to_string(),
            scopes(&[
                "urn:cap:ledger:*",
                "urn:cap:store:read:graph:*",
                "urn:cap:store:write:graph:*",
            ])
        )]
    );
    assert_eq!(
        declared("urn:iki:ledger:evidence-kind:name:github-pull"),
        vec![
            ("Source".to_string(), scopes(&["urn:cap:ledger:read:*"])),
            ("Exists".to_string(), scopes(&["urn:cap:ledger:read:*"])),
        ]
    );
}

/// A withdrawal after the read must stop the claim in its own update.
#[test]
fn a_ready_acknowledgment_withdrawn_during_a_claim_prevents_the_claim() {
    let (cell, armed, fired) = racing();
    let kernel = cell.get().unwrap();
    append(kernel, "Contract", &[]);
    let condition = format!("@prefix ledger: <{NS}> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> . [] a ledger:Condition ; ledger:requires [ rdfs:label \"the owner signs off\" ; ledger:partyPrincipal <{OWNER}> ] .");
    sink(
        kernel,
        "urn:iki:ledger:item:1:condition",
        &[("when", "ready"), ("content", &condition)],
    );
    let owner = worker(OWNER);
    try_as(
        kernel,
        &owner,
        Verb::Sink,
        "urn:iki:ledger:acknowledgment",
        &[("item", "1"), ("when", "ready"), ("requirement", "1")],
    )
    .unwrap();
    let made: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &format!("SELECT ?a WHERE {{ GRAPH ?g {{ ?a a <{NS}Acknowledgment> }} }}"),
    ))
    .unwrap();
    let made = made["results"]["bindings"][0]["a"]["value"]
        .as_str()
        .unwrap();
    *armed.lock().unwrap() = Some(Request::new(Verb::Sink, Iri::parse("urn:iki:store:update").unwrap()).with_arg("content", ArgRef::Inline(format!("INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ <urn:iki:ledger:default:comment:withdrawn-in-flight> a <{NS}Comment> ; <{NS}withdraws> <{made}> ; <{NS}committer> <{OWNER}> }} }}").into_bytes())));
    match try_verb(
        kernel,
        Verb::Sink,
        "urn:iki:ledger:claim",
        &[("item", "1"), ("content", "worker")],
    ) {
        Err(Error::Conflict(why)) => assert!(why.contains("owner signs off"), "{why}"),
        other => panic!("expected refusal: {other:?}"),
    }
    assert_eq!(fired.load(Ordering::SeqCst), 1);
    let rows: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &format!("SELECT ?e WHERE {{ GRAPH ?g {{ ?e a <{NS}ClaimEvent> }} }}"),
    ))
    .unwrap();
    assert!(
        rows["results"]["bindings"].as_array().unwrap().is_empty(),
        "{rows}"
    );
}

#[test]
fn a_closed_party_without_its_evidence_is_stuck_as_things_stand() {
    let kernel = host();
    release(&kernel);
    close_with(&kernel, "#2", PULL);
    close_with(&kernel, "#3", PULL);
    close_with(&kernel, "#4", PULL);
    let item_parties_only = format!(
        "@prefix ledger: <{NS}> . [] a ledger:Condition; ledger:requires [
            ledger:partyLink ledger:parent; ledger:partyLabel \"pin-move\";
            <http://www.w3.org/2000/01/rdf-schema#label> \"each pin move has CI\";
            ledger:evidenceKind <urn:iki:ledger:evidence-kind:name:github-actions-run>
        ] ."
    );
    declare(&kernel, "1", &item_parties_only);
    assert_eq!(close_document(&kernel, "1")["state"], "stuck");
    assert_eq!(stuck(&kernel, "1"), "true\n");
    assert_eq!(met(&kernel, "1"), "false\n");
    assert_eq!(
        source(&kernel, &condition_iri("1"), &[]),
        "#1: close condition cannot be met as things stand; 0 of 1 requirement met. No ready condition.\n\
         requirement 1, each pin move has CI: not met; 0 of 3 parties done.\n\
         \x20 #2 Move web's pin: closed done, but without a CI run (needs a person).\n\
         \x20 #3 Move cli's pin: closed done, but without a CI run (needs a person).\n\
         \x20 #4 Move docs' pin: closed done, but without a CI run (needs a person).\n"
    );
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    assert!(doctor.contains(
        "  condition-stuck #1's close condition cannot be met as things stand. #2 is closed done without a CI run.\n"
    ), "{doctor}");
    let ask = "urn:iki:ledger:item:1:condition:use:close:stuck";
    let reader = Capability::scoped([
        "urn:cap:ledger:read:default".to_string(),
        graph_read("default"),
    ]);
    assert_eq!(
        try_as(&kernel, &reader, Verb::Exists, ask, &[]).unwrap(),
        "true\n"
    );
    assert!(matches!(
        try_as(&kernel, &grant(&["comment"]), Verb::Exists, ask, &[]),
        Err(Error::Denied(_))
    ));
    let before = graph(&kernel);
    match try_verb(&kernel, Verb::Sink, CLOSE, &[("item", "#1")]) {
        Err(Error::Conflict(why)) => assert_eq!(
            why.to_string(),
            "#1 was not closed: its close condition is not met. Each pin move has CI: #2 is closed done without a CI run; #3 is closed done without a CI run; #4 is closed done without a CI run. Nothing was written. Read urn:iki:ledger:item:1:condition for what is missing, or send the close again with override= and the reason."
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(graph(&kernel), before);

    for number in ["#2", "#3", "#4"] {
        sink(&kernel, "urn:iki:ledger:reopen", &[("item", number)]);
        assert_eq!(close_document(&kernel, "1")["state"], "waiting");
        assert_eq!(stuck(&kernel, "1"), "false\n");
        close_with(&kernel, number, RUN);
    }
    assert_eq!(close_document(&kernel, "1")["state"], "met");
    assert_eq!(stuck(&kernel, "1"), "false\n");
    assert_eq!(met(&kernel, "1"), "true\n");
}

/// The JSON gaps expose the same rows as the Turtle face and the published query.
fn gap_class(kernel: &Kernel, item: &str, why: &str) -> String {
    let close = close_document(kernel, item);
    let rows = close["missing"].as_array().unwrap();
    let matches: Vec<_> = rows.iter().filter(|r| r["why"] == why).collect();
    assert_eq!(matches.len(), 1, "{close}");
    matches[0]["class"].as_str().unwrap().into()
}

#[test]
fn a_party_closed_without_done_needs_a_person() {
    let kernel = host();
    append(&kernel, "Governed", &[]);
    append(&kernel, "Child", &[]);
    declare(&kernel, "1", ONE_CHILD);
    link(&kernel, "#2", "#1", "parent");
    assert_eq!(gap_class(&kernel, "1", "open"), "waiting");
    sink(&kernel, CLOSE, &[("item", "#2"), ("reason", "wontfix")]);
    assert_eq!(
        gap_class(&kernel, "1", "closed, not done"),
        "needs-a-person"
    );
    assert_eq!(stuck(&kernel, "1"), "true\n");
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    assert!(doctor.contains(concat!(
        "  condition-stuck #1's close condition cannot be met as things stand. #2 is closed, but not done.\n",
        "  remedy for condition-stuck on #1: reopen or fix the named party, or add a party if more are needed. ",
        "Remove the condition or declare it again, or, if it allows an override, close with an override and give its reason.\n"
    )), "{doctor}");
    assert_eq!(source(&kernel, "urn:iki:ledger:ledgers", &[]), concat!(
        "default                       1 open      2 total      1 ready  urn:iki:ledger:graph:default (1 open item with a stuck close condition)\n",
        "\n1 ledger(s)\n",
    ));
    assert!(
        source(&kernel, "urn:iki:ledger:ledgers", &[("as", "text/turtle")])
            .contains("\tledger:conditionStuckCount 1 ;\n")
    );
    // The doctor's check is for OPEN items, unlike the condition resource itself.
    let answer = sink(
        &kernel,
        CLOSE,
        &[("item", "#1"), ("override", "The child is moot")],
    );
    assert!(answer.contains("The child is moot"), "{answer}");
    assert_eq!(stuck(&kernel, "1"), "true\n");
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    assert!(!doctor.contains("condition-stuck #1"), "{doctor}");
}

#[test]
fn a_party_shortage_waits_only_while_an_existing_party_is_in_progress() {
    let kernel = host();
    append(&kernel, "Governed", &[]);
    append(&kernel, "Child", &[]);
    let declaration = ONE_CHILD.replace(
        "ledger:partyLink ledger:parent",
        "ledger:minParties 2 ; ledger:partyLink ledger:parent",
    );
    declare(&kernel, "1", &declaration);
    link(&kernel, "#2", "#1", "parent");
    assert_eq!(gap_class(&kernel, "1", "too few parties"), "waiting");
    sink(&kernel, CLOSE, &[("item", "#2")]);
    assert_eq!(gap_class(&kernel, "1", "too few parties"), "needs-a-person");
    assert_eq!(stuck(&kernel, "1"), "true\n");
}

#[test]
fn a_principal_waits_until_their_own_withdrawal_leaves_no_standing_acknowledgment() {
    let kernel = host();
    append(&kernel, "Governed", &[]);
    let declaration = format!(
        "@prefix ledger: <{NS}> . @prefix kind: <urn:iki:ledger:evidence-kind:name:> .
         [] a ledger:Condition ; ledger:requires [
         <http://www.w3.org/2000/01/rdf-schema#label> \"approval\" ;
         ledger:partyPrincipal <{OWNER}> ; ledger:evidenceKind kind:github-pull, kind:github-actions-run ] ."
    );
    declare(&kernel, "1", &declaration);
    assert_eq!(gap_class(&kernel, "1", "not acknowledged"), "waiting");
    let owner = worker(OWNER);
    ack(&kernel, &owner, &[("requirement", "1"), ("evidence", PULL)]).unwrap();
    assert_eq!(gap_class(&kernel, "1", "evidence missing"), "waiting");
    let close = close_document(&kernel, "1");
    let made = close["requirements"][0]["parties"][0]["by"][0]
        .as_str()
        .unwrap();
    ack(&kernel, &owner, &[("withdraw", made)]).unwrap();
    assert_eq!(
        gap_class(&kernel, "1", "not acknowledged"),
        "needs-a-person"
    );
    assert_eq!(stuck(&kernel, "1"), "true\n");
    assert_eq!(
        source(&kernel, &condition_iri("1"), &[]),
        "#1: close condition cannot be met as things stand; 0 of 1 requirement met. No ready condition.\n\
         requirement 1, approval: not met; 0 of 1 party done.\n\
         \x20 urn:iki:host:gonk:client:owner: withdrew its acknowledgment and has not acknowledged again (needs a person).\n"
    );
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    assert!(doctor.contains(concat!(
        "  condition-stuck #1's close condition cannot be met as things stand. ",
        "urn:iki:host:gonk:client:owner withdrew its acknowledgment and has not acknowledged again.\n"
    )), "{doctor}");
    ack(
        &kernel,
        &owner,
        &[("requirement", "1"), ("evidence", &format!("{PULL} {RUN}"))],
    )
    .unwrap();
    assert_eq!(close_document(&kernel, "1")["state"], "met");
}

#[test]
fn an_unregistered_kind_needs_a_person_even_when_a_principal_can_acknowledge_again() {
    let kernel = host();
    append(&kernel, "Governed", &[]);
    let declaration = format!(
        "@prefix ledger: <{NS}> . @prefix kind: <urn:iki:ledger:evidence-kind:name:> .
         [] a ledger:Condition ; ledger:requires [
         <http://www.w3.org/2000/01/rdf-schema#label> \"approval\" ;
         ledger:partyPrincipal <{OWNER}> ; ledger:evidenceKind kind:github-pull ] ."
    );
    declare(&kernel, "1", &declaration);
    ack(&kernel, &worker(OWNER), &[("requirement", "1")]).unwrap();
    assert_eq!(gap_class(&kernel, "1", "evidence missing"), "waiting");
    // An older host configuration could have registered this kind at declaration time.
    // Add it to the fixture as if the host configuration had since changed.
    let query = format!(
        "PREFIX ledger: <{NS}> PREFIX kind: <urn:iki:ledger:evidence-kind:name:>
         WITH <urn:iki:ledger:graph:default>
         INSERT {{ ?r ledger:evidenceKind kind:jenkins-run }}
         WHERE {{ ?r ledger:evidenceKind kind:github-pull }}"
    );
    sink(&kernel, "urn:iki:store:update", &[("content", &query)]);
    assert_eq!(close_document(&kernel, "1")["state"], "waiting");
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert_eq!(
        face.lines().last().unwrap().split_once(", but without ").unwrap().1,
        "a pull request and evidence of the kind jenkins-run, which this host does not register (waiting for some evidence and needs a person for the rest)."
    );
    ack(
        &kernel,
        &worker(OWNER),
        &[("requirement", "1"), ("evidence", PULL)],
    )
    .unwrap();
    assert_eq!(
        gap_class(&kernel, "1", "evidence missing"),
        "needs-a-person"
    );
    assert_eq!(stuck(&kernel, "1"), "true\n");
}

/// A party in another ledger is read through its mirror (ledger #5136). Behind a mirror an
/// older release wrote, which carries no close reason or evidence, it needs a person, and every
/// face says how to refresh the mirror.
#[test]
fn a_party_behind_an_older_mirror_needs_a_person() {
    let kernel = host();
    let item = append_iri(&kernel, "Governed", &[]);
    let receipt = sink(
        &kernel,
        "urn:iki:ledger:other:append",
        &[("content", "Away")],
    );
    let party = receipt.split_whitespace().nth(1).unwrap();
    sink(
        &kernel,
        "urn:iki:ledger:other:link",
        &[("item", party), ("content", &item), ("type", "parent")],
    );
    declare(&kernel, "1", ONE_CHILD);
    // Open behind a current mirror: waiting, as a party here is.
    assert_eq!(gap_class(&kernel, "1", "open"), "waiting");
    assert_eq!(stuck(&kernel, "1"), "false\n");
    // As 0.27.8 wrote it: no format, no close facts.
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "PREFIX ledger: <{NS}> WITH <urn:iki:ledger:graph:default> \
                 DELETE {{ ?m ledger:mirrorFormat ?f }} WHERE {{ ?m ledger:mirrorFormat ?f }}"
            ),
        )],
    );
    assert_eq!(
        gap_class(&kernel, "1", "mirror from an older release"),
        "needs-a-person"
    );
    assert_eq!(stuck(&kernel, "1"), "true\n");
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains(
            "in the ledger other, and its mirror here was written by an older release, with no \
             close reason or evidence; link it again from other to refresh the mirror (needs a \
             person).\n"
        ),
        "{face}"
    );
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    assert!(doctor.contains(&format!(
        "  condition-stuck #1's close condition cannot be met as things stand. {party} is in the ledger other, and its mirror here was written by an older release, with no close reason or evidence; link it again from other to refresh the mirror.\n"
    )), "{doctor}");
    // The remedy the words give: the link sent again rewrites the mirror in the new format.
    sink(
        &kernel,
        "urn:iki:ledger:other:link",
        &[("item", party), ("content", &item), ("type", "parent")],
    );
    assert_eq!(gap_class(&kernel, "1", "open"), "waiting");
}

/// A `related` edge into another ledger has no mirror, so its party's close cannot be read here.
#[test]
fn a_related_party_in_another_ledger_needs_a_person() {
    let kernel = host();
    append(&kernel, "Governed", &[]);
    let receipt = sink(
        &kernel,
        "urn:iki:ledger:other:append",
        &[("content", "Away")],
    );
    let party = receipt.split_whitespace().nth(1).unwrap();
    link(&kernel, "1", party, "related");
    declare(
        &kernel,
        "1",
        &ONE_CHILD.replace("ledger:parent", "ledger:related"),
    );
    assert_eq!(
        gap_class(&kernel, "1", "in another ledger"),
        "needs-a-person"
    );
    let face = source(&kernel, &condition_iri("1"), &[]);
    assert!(
        face.contains(
            "in the ledger other; its close evidence is not mirrored here (needs a person).\n"
        ),
        "{face}"
    );
}

#[test]
fn the_inventory_counts_the_same_open_stuck_items_as_the_doctor_in_constant_queries() {
    let kernel = host();
    let mut rng = Lcg(4830);
    let mut expected = Vec::new();
    let mut met_count = 0;
    let mut waiting_count = 0;
    for n in 0..24 {
        let number = (3 * n + 1).to_string();
        let item = format!("#{number}");
        append(&kernel, "Governed", &[]);
        let relation = ["parent", "related", "blocks"][rng.next(3) as usize];
        for k in 1..=2 {
            let party = format!("#{}", 3 * n + 1 + k);
            append(&kernel, "Party", &[]);
            // Parties can be filtered by label, and an outbound related link counts too.
            if rng.next(5) != 0 {
                if relation == "related" && rng.next(2) == 0 {
                    link(&kernel, &item, &party, relation);
                } else {
                    link(&kernel, &party, &item, relation);
                }
                if rng.next(4) != 0 {
                    label(&kernel, &party, "pin-move");
                }
            }
            match rng.next(4) {
                0 => (),
                1 => {
                    sink(&kernel, CLOSE, &[("item", &party), ("reason", "wontfix")]);
                }
                2 => {
                    close_with(&kernel, &party, PULL);
                }
                _ => {
                    sink(&kernel, CLOSE, &[("item", &party)]);
                }
            }
        }
        let declaration = format!(
            "@prefix ledger: <{NS}> . @prefix kind: <urn:iki:ledger:evidence-kind:name:> .
             [] a ledger:Condition ; ledger:requires [
             <http://www.w3.org/2000/01/rdf-schema#label> \"party work\" ;
             ledger:partyLink ledger:{relation} ; ledger:minParties {} ;
             {} ledger:evidenceKind kind:github-pull ] .",
            1 + rng.next(2),
            if rng.next(2) == 0 {
                "ledger:partyLabel \"pin-move\" ;"
            } else {
                ""
            },
        );
        declare(&kernel, &number, &declaration);
        let state = close_document(&kernel, &number)["state"]
            .as_str()
            .unwrap()
            .to_string();
        if rng.next(5) == 0 {
            sink(&kernel, CLOSE, &[("item", &item), ("reason", "wontfix")]);
        } else {
            match state.as_str() {
                "stuck" => expected.push(number.parse::<i64>().unwrap()),
                "waiting" => waiting_count += 1,
                "met" => met_count += 1,
                _ => panic!("{state}"),
            }
        }
    }
    assert!(!expected.is_empty() && met_count > 0 && waiting_count > 0);
    let doctor: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        "urn:iki:ledger:doctor",
        &[("as", "application/json")],
    ))
    .unwrap();
    let mut actual: Vec<i64> = doctor["problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|problem| problem["check"] == "condition-stuck")
        .map(|problem| problem["item"]["number"].as_i64().unwrap())
        .collect();
    actual.sort();
    assert_eq!(actual, expected);
    let trace = Arc::new(Trace::default());
    let reader = Capability::scoped([
        "urn:cap:ledger:read:default".to_string(),
        graph_read("default"),
    ]);
    let repr = block_on(
        kernel.issue_traced(
            Request::new(Verb::Source, Iri::parse("urn:iki:ledger:ledgers").unwrap())
                .with_arg("as", ArgRef::Inline(b"application/json".to_vec())),
            &reader,
            trace.clone(),
        ),
    )
    .unwrap();
    let inventory: serde_json::Value = serde_json::from_slice(&repr.bytes).unwrap();
    assert_eq!(inventory["ledgers"][0]["condition_stuck"], expected.len());
    let plain = source(&kernel, "urn:iki:ledger:ledgers", &[]);
    assert!(
        plain.lines().next().unwrap().ends_with(&format!(
            " ({} open items with a stuck close condition)",
            expected.len()
        )),
        "{plain}"
    );
    let events = trace.0.lock().unwrap();
    assert_eq!(
        events.len(),
        10,
        "inventory, one totals and stuck query, and eight readiness reads (ledger #5503): {events:?}"
    );
    assert!(events
        .iter()
        .any(|event| event.target.as_str() == "urn:iki:store:graph-select"));
}

#[test]
fn unmet_listing_tracks_multiple_gaps_evidence_and_reopens_once_per_item() {
    let kernel = host();
    release(&kernel);
    let check = |expected: usize| {
        let args = [("condition", "unmet"), ("as", "application/json")];
        let doc: serde_json::Value =
            serde_json::from_str(&source(&kernel, "urn:iki:ledger:items", &args)).unwrap();
        assert_eq!(doc["count"], expected);
        assert_eq!(doc["total"], expected);
        if expected > 0 {
            assert_eq!(doc["items"][0]["number"], 1);
        }
        assert_eq!(
            source(&kernel, "urn:iki:ledger:count", &[("condition", "unmet")]),
            format!("{expected}\n")
        );
        assert_eq!(
            met(&kernel, "1"),
            if expected == 1 { "false\n" } else { "true\n" }
        );
    };
    check(1);
    ack(&kernel, &worker(OWNER), &[("requirement", "2")]).unwrap();
    for child in ["#2", "#3", "#4"] {
        close_with(&kernel, child, &format!("{PULL} {RUN}"));
    }
    check(0);
    sink(&kernel, "urn:iki:ledger:reopen", &[("item", "#2")]);
    check(1);
    close_with(&kernel, "#2", PULL);
    assert_eq!(stuck(&kernel, "1"), "true\n");
    check(1);
}
