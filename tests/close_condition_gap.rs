//! **The close-condition gap, turned around** (ledger #4754 pinned it; ledger #4825 builds step 1
//! of `docs/design/close-condition.md`).
//!
//! - a parent whose child is still open, and whose other child was closed with no pull request,
//!   closed `done` all the same before the build: nothing in the item said what "done" required.
//!   With a close condition declared, that close is now refused, naming `#3` as open and `#2` as
//!   closed without its evidence, and nothing is written;
//!
//! The write-shape tests below still hold, and are why the condition is not a write shape:
//! - the strongest check that can be configured today, a refusing write shape, sees only the
//!   close's would-be status event and none of the store. A shape that asks for the closed
//!   item's title refuses a close of an item that has one, because the item's title is not in
//!   the graph the shape is given;
//! - and a shape that walks from the closed item to its children cannot be written at all for
//!   the validator this ledger builds against (ikigai-shacl with default features off, which
//!   refuses an inverse path). A shape that cannot be loaded refuses nothing, so the close
//!   lands with a child still open, and only the trace says why.
//!
//! The last two tests run the published missing query, `src/condition/missing.rq` (the note's
//! query, moved there by the build), against a real store with a condition written in the
//! vocabulary by hand: it names every gap it promises to (too few parties, an open party, a party
//! closed but not done, a kind not shown, an unregistered kind, a principal who withdrew), and
//! answers nothing for a condition that holds.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use futures::executor::block_on;
use ikigai_core::{
    ArgRef, Capability, Description, EndpointSpace, Error, Exact, Fallback, FnEndpoint, Iri,
    Kernel, ReprType, Representation, Request, Space, TraceEvent, Tracer, Verb,
};
use ikigai_ledger::shapes::UNLOADED_NOTE;
use ikigai_ledger::{ShapeOutcome, SpaceConfig, WriteKind};
use ikigai_store::DurableStore;

const CLOSE: &str = "urn:iki:ledger:close";

/// "Every child of the closed item is closed": a SHACL path from the close's status event to
/// its item, back along `parent` to each child, and on to that child's status.
const EVERY_CHILD_CLOSED: &str = "urn:test:shape:every-child-closed";
const EVERY_CHILD_CLOSED_TTL: &str = r#"@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
<urn:test:shape:every-child-closed> a sh:NodeShape ;
  sh:targetClass ledger:StatusEvent ;
  sh:property [ sh:path ( ledger:onItem [ sh:inversePath ledger:parent ] ledger:status ) ;
                sh:in ( ledger:closed ) ;
                sh:message "every child of a closed item is closed" ] ."#;

/// "The closed item has a title": a forward path from the status event to a fact every item in
/// the store holds.
const HAS_A_TITLE: &str = "urn:test:shape:has-a-title";
const HAS_A_TITLE_TTL: &str = r#"@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix dcterms: <http://purl.org/dc/terms/> .
<urn:test:shape:has-a-title> a sh:NodeShape ;
  sh:targetClass ledger:StatusEvent ;
  sh:property [ sh:path ( ledger:onItem dcterms:title ) ;
                sh:minCount 1 ;
                sh:message "a closed item has a title" ] ."#;

fn turtle(text: &'static str) -> FnEndpoint {
    FnEndpoint::new("shape", move |_| {
        Ok(Representation::new(
            ReprType::new("text/turtle"),
            text.as_bytes().to_vec(),
        ))
    })
    .with_description(Description::new("shape").verb(Verb::Source))
}

/// A kernel with the store, the SHACL validator, both shapes as resources, and the ledger.
fn kernel_with(config: SpaceConfig) -> Kernel {
    let shapes = EndpointSpace::new()
        .bind(
            Exact::new(EVERY_CHILD_CLOSED),
            turtle(EVERY_CHILD_CLOSED_TTL),
        )
        .bind(Exact::new(HAS_A_TITLE), turtle(HAS_A_TITLE_TTL));
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(
            DurableStore::in_memory().expect("an in-memory store"),
        )) as Arc<dyn Space>,
        Arc::new(ikigai_shacl::space()) as Arc<dyn Space>,
        Arc::new(shapes) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(config)) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
}

#[derive(Default)]
struct Trace(Mutex<Vec<TraceEvent>>);
impl Tracer for Trace {
    fn record(&self, event: TraceEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Trace {
    /// Every note under `key`, on any span.
    fn notes(&self, key: &str) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .flat_map(|e| e.notes.iter())
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .collect()
    }
}

/// #1 a contract change; #2 and #3 its follow-ups in two dependent repositories, each `parent`
/// #1. #2 is closed `done` with no evidence at all; #3 is still open.
fn cascade(kernel: &Kernel) {
    for title in [
        "Change the shared contract",
        "Move web's pin",
        "Move cli's pin",
    ] {
        append(kernel, title, &[]);
    }
    for child in ["#2", "#3"] {
        sink(
            kernel,
            "urn:iki:ledger:link",
            &[("item", child), ("content", "#1"), ("type", "parent")],
        );
    }
    sink(kernel, CLOSE, &[("item", "#2")]);
}

fn status(kernel: &Kernel, number: &str) -> String {
    source(kernel, &format!("urn:iki:ledger:item:{number}"), &[])
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn a_parent_with_a_close_condition_is_not_closed_while_a_child_is_open_or_lacks_evidence() {
    let kernel = kernel_with(
        SpaceConfig::default().evidence_kinds(ikigai_ledger::condition::shipped_evidence_kinds()),
    );
    cascade(&kernel);
    assert!(
        status(&kernel, "3").contains("open"),
        "{}",
        status(&kernel, "3")
    );
    sink(
        &kernel,
        "urn:iki:ledger:item:1:condition",
        &[(
            "content",
            "@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
             @prefix kind: <urn:iki:ledger:evidence-kind:name:> .
             [] a ledger:Condition ; ledger:requires [ rdfs:label \"each follow-up lands\" ;
                ledger:partyLink ledger:parent ; ledger:evidenceKind kind:github-pull ] .",
        )],
    );

    let error = try_verb(&kernel, Verb::Sink, CLOSE, &[("item", "#1")])
        .expect_err("the condition is not met");

    match error {
        Error::Conflict(why) => assert_eq!(
            why,
            "#1 was not closed: its close condition is not met. Each follow-up lands: #2 is \
             closed done without a pull request; #3 is open. Nothing was written. Read \
             urn:iki:ledger:item:1:condition for what is missing, or send the close again with \
             override= and the reason."
        ),
        other => panic!("{other:?}"),
    }
    assert!(
        status(&kernel, "1").contains("open"),
        "{}",
        status(&kernel, "1")
    );
}

#[test]
fn a_shape_that_reads_the_item_sees_only_the_would_be_event() {
    let kernel = kernel_with(SpaceConfig::default().write_shape(
        "default",
        HAS_A_TITLE,
        &[WriteKind::Close],
        ShapeOutcome::Refuse,
    ));
    append(&kernel, "Change the shared contract", &[]);
    assert!(
        source(&kernel, "urn:iki:ledger:item:1", &[]).contains("Change the shared contract"),
        "#1 has a title in the store"
    );

    let error = try_verb(&kernel, Verb::Sink, CLOSE, &[("item", "#1")])
        .expect_err("the shape is not given #1's title");

    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert!(error.to_string().contains(HAS_A_TITLE), "{error}");
    assert!(
        status(&kernel, "1").contains("open"),
        "{}",
        status(&kernel, "1")
    );
}

#[test]
fn a_shape_over_the_children_cannot_be_loaded_and_so_refuses_nothing() {
    let kernel = kernel_with(SpaceConfig::default().write_shape(
        "default",
        EVERY_CHILD_CLOSED,
        &[WriteKind::Close],
        ShapeOutcome::Refuse,
    ));
    cascade(&kernel);
    assert!(
        status(&kernel, "3").contains("open"),
        "{}",
        status(&kernel, "3")
    );

    let request = Request::new(Verb::Sink, Iri::parse(CLOSE).unwrap())
        .with_arg("item", ArgRef::Inline(b"#1".to_vec()));
    let trace = Arc::new(Trace::default());
    let answer = block_on(kernel.issue_traced(request, &Capability::root(), trace.clone()))
        .map(|repr| String::from_utf8_lossy(&repr.bytes).into_owned())
        .expect("a shape that cannot be loaded refuses nothing");

    assert!(answer.starts_with("closed #1"), "{answer}");
    assert!(
        status(&kernel, "1").contains("closed"),
        "{}",
        status(&kernel, "1")
    );
    let unloaded = trace.notes(UNLOADED_NOTE);
    assert!(
        unloaded
            .iter()
            .any(|note| note.contains(EVERY_CHILD_CLOSED)),
        "the trace names the shape that was not loaded: {unloaded:?}"
    );
}

// --------------------------------------------------------- the published missing query

/// The published missing query, `src/condition/missing.rq`, for `item`, with the kinds the note
/// names (a pull request and a CI run) as the host's: `jenkins-run` is registered by nobody.
/// Its lists first, through the published `src/condition/lists.rq`.
fn missing_query(kernel: &Kernel, item: &str) -> String {
    let kinds: Vec<_> = ikigai_ledger::condition::shipped_evidence_kinds()
        .into_iter()
        .filter(|kind| kind.name() != "github-commit")
        .collect();
    let graph = "urn:iki:ledger:graph:default";
    let listed: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &ikigai_ledger::condition::lists_query(graph, item).expect("the lists query fills"),
    ))
    .expect("SPARQL JSON results");
    let mut lists = ikigai_ledger::condition::Lists::default();
    for row in listed["results"]["bindings"].as_array().expect("bindings") {
        lists
            .push(
                row["list"]["value"].as_str().expect("a list"),
                row["iri"]["value"].as_str().expect("an IRI"),
            )
            .expect("a listed IRI");
    }
    ikigai_ledger::condition::missing_query(graph, item, &kinds, &lists)
        .expect("the template fills")
}

/// A raw write to the default ledger's graph, in the proposed vocabulary.
fn raw(kernel: &Kernel, triples: &str) {
    sink(
        kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "PREFIX ledger: <https://ikigai-rs.dev/ns/ledger#> \
                 PREFIX kind: <urn:iki:ledger:evidence-kind:name:> \
                 INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ {triples} }} }}"
            ),
        )],
    );
}

/// The missing query's rows for `item`, as `(requirement suffix, party, why, kind name)`, with
/// each item party named by its number in `iris` and each kind by its name.
fn missing(kernel: &Kernel, item: &str, iris: &[String]) -> Vec<(String, String, String, String)> {
    let answer: serde_json::Value =
        serde_json::from_str(&select(kernel, &missing_query(kernel, item)))
            .expect("SPARQL JSON results");
    let value = |row: &serde_json::Value, name: &str| {
        row[name]["value"].as_str().unwrap_or_default().to_string()
    };
    let mut rows: Vec<_> = answer["results"]["bindings"]
        .as_array()
        .expect("bindings")
        .iter()
        .map(|row| {
            let requirement = value(row, "req");
            let requirement = requirement
                .rsplit(':')
                .next()
                .unwrap_or_default()
                .to_string();
            let party = value(row, "party");
            let party = iris
                .iter()
                .position(|iri| *iri == party)
                .map(|n| format!("#{}", n + 1))
                .unwrap_or(party);
            let kind = value(row, "kind");
            let kind = kind
                .strip_prefix("urn:iki:ledger:evidence-kind:name:")
                .unwrap_or(&kind)
                .to_string();
            (requirement, party, value(row, "why"), kind)
        })
        .collect();
    rows.sort();
    rows
}

fn row(requirement: &str, party: &str, why: &str, kind: &str) -> (String, String, String, String) {
    (requirement.into(), party.into(), why.into(), kind.into())
}

#[test]
fn the_notes_missing_query_names_each_gap() {
    let kernel = kernel();
    let iris: Vec<String> = ["Contract", "Web", "Cli", "Docs", "Retired"]
        .iter()
        .map(|title| append_iri(&kernel, title, &[]))
        .collect();
    for child in ["#2", "#3", "#4", "#5"] {
        sink(
            &kernel,
            "urn:iki:ledger:link",
            &[("item", child), ("content", "#1"), ("type", "parent")],
        );
        sink(
            &kernel,
            "urn:iki:ledger:label",
            &[("item", child), ("content", "pin-move")],
        );
    }
    // #2 closed with no evidence; #3 open; #4 closed with a pull request and a CI run; #5
    // closed wontfix.
    sink(&kernel, CLOSE, &[("item", "#2")]);
    sink(
        &kernel,
        CLOSE,
        &[
            ("item", "#4"),
            (
                "evidence",
                "https://github.com/a/b/pull/9 https://github.com/a/b/actions/runs/77",
            ),
        ],
    );
    sink(&kernel, CLOSE, &[("item", "#5"), ("reason", "wontfix")]);
    let item = &iris[0];
    let c = format!("{item}:condition:close:t");
    raw(
        &kernel,
        &format!(
            "<{item}> ledger:closeWhen <{c}> .
             <{c}> a ledger:Condition ; ledger:onItem <{item}> ;
                 ledger:requires <{c}:r1>, <{c}:r2>, <{c}:r3>, <{c}:r4> .
             <{c}:r1> ledger:partyLink ledger:parent ; ledger:partyLabel \"pin-move\" ;
                 ledger:minParties 5 ;
                 ledger:evidenceKind kind:github-pull, kind:github-actions-run .
             <{c}:r2> ledger:partyPrincipal <urn:test:p>, <urn:test:q> ;
                 ledger:evidenceKind kind:github-pull, kind:github-actions-run .
             <{c}:r3> ledger:partyLink ledger:related .
             <{c}:r4> ledger:partyLink ledger:parent ; ledger:evidenceKind kind:jenkins-run .
             <{item}:comment:a1> a ledger:Comment, ledger:Acknowledgment ; ledger:onItem <{item}> ;
                 ledger:acknowledges <{c}:r2> ; ledger:committer <urn:test:p> ;
                 ledger:evidence <https://github.com/a/b/pull/1> .
             <{item}:comment:a2> a ledger:Comment, ledger:Acknowledgment ; ledger:onItem <{item}> ;
                 ledger:acknowledges <{c}:r2> ; ledger:committer <urn:test:p> ;
                 ledger:evidence <https://github.com/a/b/actions/runs/5> .
             <{item}:comment:a3> a ledger:Comment, ledger:Acknowledgment ; ledger:onItem <{item}> ;
                 ledger:acknowledges <{c}:r2> ; ledger:committer <urn:test:q> ;
                 ledger:evidence <https://github.com/a/b/pull/1> .
             <{item}:comment:a4> a ledger:Comment ; ledger:onItem <{item}> ;
                 ledger:committer <urn:test:q> ; ledger:withdraws <{item}:comment:a3> .
             <{item}:comment:a5> a ledger:Comment ; ledger:onItem <{item}> ;
                 ledger:committer <urn:test:q> ; ledger:withdraws <{item}:comment:a1> ."
        ),
    );

    let mut expected = vec![
        // Four parties, five needed; #2 shows neither kind; #3 is open; #4 is done; #5 is not.
        row("r1", "", "too few parties", ""),
        row("r1", "#2", "evidence missing", "github-actions-run"),
        row("r1", "#2", "evidence missing", "github-pull"),
        row("r1", "#3", "open", ""),
        row("r1", "#5", "closed, not done", ""),
        // p's two acknowledgments join to both kinds, and q cannot withdraw p's (a5); q
        // withdrew its own (a4), so it has not acknowledged.
        row("r2", "urn:test:q", "not acknowledged", ""),
        // Nothing is related to #1.
        row("r3", "", "too few parties", ""),
        // No host registers jenkins-run, so every done party lacks it: the query fails closed.
        row("r4", "#2", "evidence missing", "jenkins-run"),
        row("r4", "#3", "open", ""),
        row("r4", "#4", "evidence missing", "jenkins-run"),
        row("r4", "#5", "closed, not done", ""),
    ];
    expected.sort();
    assert_eq!(missing(&kernel, item, &iris), expected);

    // #4 reopened and closed again without evidence: its standing close is the later one.
    sink(&kernel, "urn:iki:ledger:reopen", &[("item", "#4")]);
    sink(&kernel, CLOSE, &[("item", "#4")]);
    let rows = missing(&kernel, item, &iris);
    for kind in ["github-actions-run", "github-pull"] {
        assert!(
            rows.contains(&row("r1", "#4", "evidence missing", kind)),
            "{rows:?}"
        );
    }
}

#[test]
fn the_notes_missing_query_answers_nothing_when_the_condition_holds() {
    let kernel = kernel();
    let iris: Vec<String> = ["Contract", "Web"]
        .iter()
        .map(|title| append_iri(&kernel, title, &[]))
        .collect();
    sink(
        &kernel,
        "urn:iki:ledger:link",
        &[("item", "#2"), ("content", "#1"), ("type", "parent")],
    );
    sink(
        &kernel,
        CLOSE,
        &[
            ("item", "#2"),
            ("evidence", "https://github.com/a/b/pull/9"),
        ],
    );
    let item = &iris[0];
    let c = format!("{item}:condition:close:t");
    raw(
        &kernel,
        &format!(
            "<{item}> ledger:closeWhen <{c}> .
             <{c}> a ledger:Condition ; ledger:onItem <{item}> ; ledger:requires <{c}:r1>, <{c}:r2> .
             <{c}:r1> ledger:partyLink ledger:parent ; ledger:evidenceKind kind:github-pull .
             <{c}:r2> ledger:partyPrincipal <urn:test:p> .
             <{item}:comment:a1> a ledger:Comment, ledger:Acknowledgment ; ledger:onItem <{item}> ;
                 ledger:acknowledges <{c}:r2> ; ledger:committer <urn:test:p> ."
        ),
    );

    assert_eq!(missing(&kernel, item, &iris), vec![]);
}
