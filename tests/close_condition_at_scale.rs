//! **A close condition costs in proportion to its item and its parties, never the ledger**
//! (ledger #4825, the first review of PR 175).
//!
//! The store's narrow write door (`urn:iki:store:graph-update`) evaluates an update against a
//! private copy of the quads its patterns can match, found by their constants and by the IRIs a
//! `VALUES` block in the same group lists, and refuses past
//! `DurableStore::with_max_scoped_copy_quads` (see `tests/close_at_scale.rs`, ledger #3256).
//! As first built, the condition's declare, re-declare and remove deleted `?r ?p ?o` (a pattern
//! with no constant at all), and the check a close carries matched `ledger:onItem`,
//! `ledger:eventSequence`, `ledger:committer`, `ledger:evidence`, `rdfs:label` and the link
//! types by predicate alone: so in a ledger of 2,500 closed items, each with its own condition,
//! acknowledgment, label and link, the store refused each of them as `InvalidArgument` on
//! `content`, an argument the close does not have.
//!
//! These tests run that shape at a small bound, so a debug build can afford it. Each failed on
//! the first build of PR 175 because of the defect.

mod common;

use std::sync::Arc;

use common::*;
use ikigai_core::{Capability, Error, Fallback, Kernel, Space, Verb};
use ikigai_ledger::condition::shipped_evidence_kinds;
use ikigai_ledger::SpaceConfig;
use ikigai_store::DurableStore;

const LIVE: &str = "urn:iki:ledger:graph:default";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const DC: &str = "http://purl.org/dc/terms/";
const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const XSD_DATETIME: &str = "http://www.w3.org/2001/XMLSchema#dateTime";
const CLOSE: &str = "urn:iki:ledger:close";
const ACK: &str = "urn:iki:ledger:acknowledgment";
const OWNER: &str = "urn:iki:host:gonk:client:owner";
const PULL: &str = "https://github.com/acme/web/pull/14";
const RUN: &str = "https://github.com/acme/web/actions/runs/77";

/// The copy bound: a few thousand quads, as `tests/close_at_scale.rs` uses.
const BOUND: usize = 2_000;

/// Filler items: each widely used predicate the condition reads is past [`BOUND`] on its own.
const FILLER: usize = 2_500;

fn kernel_bounded(bound: usize) -> Kernel {
    let store = DurableStore::in_memory()
        .expect("an in-memory store")
        .with_max_scoped_copy_quads(bound);
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            SpaceConfig::default().evidence_kinds(shipped_evidence_kinds()),
        )) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
}

/// `items` filler items written straight into the live graph as data, 200 to an update: each
/// closed done with a status event that carries evidence and a committer, labeled, the child of
/// the one before it, with its own close condition, an acknowledgment and a withdrawal.
fn fill(kernel: &Kernel, items: usize) {
    const PER_UPDATE: usize = 200;
    let at = format!("\"2020-02-01T00:00:00Z\"^^<{XSD_DATETIME}>");
    let mut first = 0;
    while first < items {
        let last = (first + PER_UPDATE).min(items);
        let mut data = String::new();
        for k in first..last {
            let item = format!("urn:iki:ledger:default:item:fill{k:08}");
            let parent = format!("urn:iki:ledger:default:item:fill{:08}", k.saturating_sub(1));
            let c = format!("{item}:condition:close:1");
            let r = format!("{c}:requirement:1");
            let ack = format!("urn:iki:ledger:default:comment:ack{k:08}");
            let withdrawal = format!("urn:iki:ledger:default:comment:withdraw{k:08}");
            data.push_str(&format!(
                "<{item}> a <{NS}Item> ; <{NS}number> {n} ; <{DC}title> \"filler {k}\" ; \
                 <{NS}status> <{NS}closed> ; <{NS}closedReason> <{NS}done> ; <{NS}label> \"pin-move\" ; \
                 <{NS}parent> <{parent}> ; <{NS}related> <{parent}> ; <{NS}blocks> <{parent}> ; \
                 <{NS}closeWhen> <{c}> ; <{DC}created> {at} ; <{DC}modified> {at} .\n\
                 <{item}:status:a> a <{NS}StatusEvent> ; <{NS}onItem> <{item}> ; \
                 <{NS}status> <{NS}closed> ; <{DC}created> {at} ; <{NS}eventSequence> 1 ; \
                 <{NS}evidence> <https://github.com/acme/web/pull/{k}> ; <{NS}committer> <{OWNER}> .\n\
                 <{c}> a <{NS}Condition> ; <{NS}onItem> <{item}> ; <{NS}overridable> true ; \
                 <{NS}requires> <{r}> ; <{NS}committer> <{OWNER}> .\n\
                 <{r}> a <{NS}Requirement> ; <{NS}onItem> <{item}> ; <{RDFS_LABEL}> \"sign-off\" ; \
                 <{NS}partyPrincipal> <{OWNER}> ; <{NS}evidenceKind> \
                 <urn:iki:ledger:evidence-kind:name:github-pull> .\n\
                 <{ack}> a <{NS}Comment>, <{NS}Acknowledgment> ; <{NS}onItem> <{item}> ; \
                 <{NS}acknowledges> <{r}> ; <{NS}committer> <{OWNER}> ; \
                 <{NS}evidence> <https://github.com/acme/web/pull/{k}> .\n\
                 <{withdrawal}> a <{NS}Comment> ; <{NS}onItem> <{item}> ; \
                 <{NS}withdraws> <{ack}> ; <{NS}committer> <{OWNER}> .\n",
                n = 1_000_000 + k
            ));
        }
        sink(
            kernel,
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
}

const CONDITION: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ;
   ledger:requires [
       rdfs:label "each dependent repository moves its pin" ;
       ledger:partyLink ledger:parent ;
       ledger:partyLabel "pin-move" ;
       ledger:minParties 2 ;
       ledger:evidenceKind kind:github-pull, kind:github-actions-run
   ] , [
       rdfs:label "related work is done" ;
       ledger:partyLink ledger:related
   ] , [
       rdfs:label "the library's owner signs off" ;
       ledger:partyPrincipal <urn:iki:host:gonk:client:owner> ;
       ledger:evidenceKind kind:github-actions-run
   ] ."#;

fn owner() -> Capability {
    let mut scopes: Vec<String> = ["read", "claim", "comment"]
        .iter()
        .map(|verb| format!("urn:cap:ledger:{verb}:default"))
        .collect();
    scopes.push(graph_read("default"));
    scopes.push(graph_write("default"));
    Capability::scoped(scopes).with_principal(OWNER).unwrap()
}

fn condition(number: &str) -> String {
    format!("urn:iki:ledger:item:{number}:condition")
}

fn landed(what: &str, result: std::result::Result<String, Error>) -> String {
    result.unwrap_or_else(|e| panic!("{what} in a ledger of {FILLER} filler items: {e}"))
}

/// #1 governed by [`CONDITION`]; #2 and #3 its children, labeled; #4 related to it.
fn governed(kernel: &Kernel) {
    for title in ["Governed", "Web's pin", "Cli's pin", "Docs"] {
        append(kernel, title, &[]);
    }
    for child in ["#2", "#3"] {
        sink(
            kernel,
            "urn:iki:ledger:link",
            &[("item", child), ("content", "#1"), ("type", "parent")],
        );
        sink(
            kernel,
            "urn:iki:ledger:label",
            &[("item", child), ("content", "pin-move")],
        );
    }
    sink(
        kernel,
        "urn:iki:ledger:link",
        &[("item", "#1"), ("content", "#4"), ("type", "related")],
    );
}

#[test]
fn a_closer_restriction_reads_no_other_items_in_the_close_update() {
    let kernel = kernel_bounded(BOUND);
    governed(&kernel);
    fill(&kernel, FILLER);
    let declaration = format!(
        "@prefix ledger: <{NS}> . @prefix rdfs: <{RDFS}> .
         [] a ledger:Condition ; ledger:requires [
           rdfs:label \"checked pin moves\" ; ledger:partyLink ledger:parent ;
           ledger:partyClosedBy <{OWNER}> ;
           ledger:evidenceKind <urn:iki:ledger:evidence-kind:name:github-pull>
         ] .",
        RDFS = "http://www.w3.org/2000/01/rdf-schema#",
    );
    sink(&kernel, &condition("1"), &[("content", &declaration)]);
    let checker = Capability::scoped([
        "urn:cap:ledger:close:default".to_string(),
        graph_read("default"),
        graph_write("default"),
    ])
    .with_principal(OWNER)
    .unwrap();
    for child in ["#2", "#3"] {
        try_as(
            &kernel,
            &checker,
            Verb::Sink,
            CLOSE,
            &[("item", child), ("evidence", PULL)],
        )
        .unwrap();
    }
    assert_eq!(
        sink(&kernel, CLOSE, &[("item", "#1")]),
        "closed #1 (done)\n"
    );
}

/// ★ The declare, the re-declare, an acknowledgment, its withdrawal, the refused and the
/// checked close and the remove each land in a ledger whose filler is past the bound on every
/// predicate the condition reads.
#[test]
fn every_condition_write_lands_in_a_ledger_past_the_bound() {
    let kernel = kernel_bounded(BOUND);
    governed(&kernel);
    fill(&kernel, FILLER);

    let said = landed(
        "the declare",
        try_verb(
            &kernel,
            Verb::Sink,
            &condition("1"),
            &[("content", CONDITION)],
        ),
    );
    assert!(
        said.starts_with("declared a close condition on #1"),
        "{said}"
    );
    let said = landed(
        "the re-declare",
        try_verb(
            &kernel,
            Verb::Sink,
            &condition("1"),
            &[("content", CONDITION)],
        ),
    );
    assert!(
        said.starts_with("declared a close condition on #1"),
        "{said}"
    );

    // An acknowledgment, withdrawn, and made again.
    landed(
        "an acknowledgment",
        try_as(
            &kernel,
            &owner(),
            Verb::Sink,
            ACK,
            &[("item", "#1"), ("requirement", "3"), ("evidence", RUN)],
        ),
    );
    let made: serde_json::Value = serde_json::from_str(&select(
        &kernel,
        &format!(
            "SELECT ?a WHERE {{ GRAPH <{LIVE}> {{ ?a a <{NS}Acknowledgment> \
             FILTER(!CONTAINS(STR(?a), \"comment:ack\")) }} }}"
        ),
    ))
    .unwrap();
    let ack = made["results"]["bindings"][0]["a"]["value"]
        .as_str()
        .expect("the acknowledgment just made")
        .to_string();
    landed(
        "a withdrawal",
        try_as(
            &kernel,
            &owner(),
            Verb::Sink,
            ACK,
            &[("item", "#1"), ("withdraw", &ack)],
        ),
    );

    // The parties are not done: the close is refused in the ledger's words.
    let refused = try_verb(&kernel, Verb::Sink, CLOSE, &[("item", "#1")])
        .expect_err("the condition is not met");
    let Error::Conflict(said) = &refused else {
        panic!("not the condition's refusal: {refused:?}");
    };
    assert!(
        said.starts_with("#1 was not closed: its close condition is not met."),
        "{said}"
    );

    for party in ["#2", "#3"] {
        landed(
            "a party's close",
            try_verb(
                &kernel,
                Verb::Sink,
                CLOSE,
                &[("item", party), ("evidence", &format!("{PULL} {RUN}"))],
            ),
        );
    }
    landed(
        "a party's close",
        try_verb(&kernel, Verb::Sink, CLOSE, &[("item", "#4")]),
    );
    landed(
        "an acknowledgment",
        try_as(
            &kernel,
            &owner(),
            Verb::Sink,
            ACK,
            &[("item", "#1"), ("requirement", "3"), ("evidence", RUN)],
        ),
    );
    assert_eq!(
        ok(
            &kernel,
            Verb::Exists,
            "urn:iki:ledger:item:1:condition:use:close:met",
            &[]
        ),
        "true\n"
    );
    let closed = landed(
        "the condition-checked close",
        try_verb(&kernel, Verb::Sink, CLOSE, &[("item", "#1")]),
    );
    assert!(closed.starts_with("closed #1 (done)"), "{closed}");

    // And the remove, on an item that still carries one.
    append(&kernel, "Another", &[]);
    landed(
        "a declare",
        try_verb(
            &kernel,
            Verb::Sink,
            &condition("5"),
            &[("content", CONDITION)],
        ),
    );
    let removed = landed(
        "the remove",
        try_verb(&kernel, Verb::Delete, &condition("5"), &[]),
    );
    assert!(
        removed.starts_with("removed the close condition from #5"),
        "{removed}"
    );
}

// ------------------------------------------------------------------------ the copy bound

/// One requirement over `#1`'s children, each closed done with a pull request and a CI run, and
/// the owner's sign-off, acknowledged with a CI run.
const PER_PARTY: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ;
   ledger:requires [
       rdfs:label "each child is done" ;
       ledger:partyLink ledger:parent ;
       ledger:evidenceKind kind:github-pull, kind:github-actions-run
   ] , [
       rdfs:label "the owner signs off" ;
       ledger:partyPrincipal <urn:iki:host:gonk:client:owner> ;
       ledger:evidenceKind kind:github-actions-run
   ] ."#;

/// A store holding `#1` with `parties` children closed done, `filler` filler items, and, when
/// `governed`, [`PER_PARTY`] on `#1`, met.
fn ledger_of(parties: usize, filler: usize, governed: bool) -> DurableStore {
    let store = DurableStore::in_memory().expect("an in-memory store");
    let kernel = kernel_over_store(store.clone());
    append(&kernel, "Governed", &[]);
    for n in 0..parties {
        let child = format!("#{}", n + 2);
        append(&kernel, &format!("Child {n}"), &[]);
        sink(
            &kernel,
            "urn:iki:ledger:link",
            &[("item", &child), ("content", "#1"), ("type", "parent")],
        );
        sink(
            &kernel,
            CLOSE,
            &[("item", &child), ("evidence", &format!("{PULL} {RUN}"))],
        );
    }
    fill(&kernel, filler);
    if governed {
        sink(&kernel, &condition("1"), &[("content", PER_PARTY)]);
        try_as(
            &kernel,
            &owner(),
            Verb::Sink,
            ACK,
            &[("item", "#1"), ("requirement", "2"), ("evidence", RUN)],
        )
        .expect("the sign-off");
    }
    store
}

fn kernel_over_store(store: DurableStore) -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            SpaceConfig::default().evidence_kinds(shipped_evidence_kinds()),
        )) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
}

/// The smallest copy bound under which `close item=#1` lands, found by bisection over fresh
/// ledgers: a refused close writes nothing, a landed one is the answer.
fn smallest_bound(parties: usize, filler: usize, governed: bool) -> usize {
    let (mut refused, mut landed) = (0usize, 512usize);
    while landed - refused > 1 {
        let bound = (refused + landed) / 2;
        let kernel = kernel_over_store(
            ledger_of(parties, filler, governed).with_max_scoped_copy_quads(bound),
        );
        match try_verb(&kernel, Verb::Sink, CLOSE, &[("item", "#1")]) {
            Ok(said) => {
                assert!(said.starts_with("closed #1"), "{said}");
                landed = bound;
            }
            Err(_) => refused = bound,
        }
    }
    landed
}

/// ★ **The bound, measured** (the design note's "the copy bound"). The quads a condition-checked
/// close copies beyond a plain close grow with its parties and not with the ledger: the same
/// with no filler and with 300 filler items (each with its own condition, acknowledgment,
/// withdrawal, label and links), and by the same step for each party added.
#[test]
fn the_copy_a_condition_adds_grows_with_its_parties_and_not_the_ledger() {
    let mut added = Vec::new();
    for parties in [1, 4, 8] {
        let plain = smallest_bound(parties, 0, false);
        let checked = smallest_bound(parties, 0, true);
        eprintln!("{parties} parties: a plain close copies {plain} quads, a checked one {checked}");
        added.push(checked - plain);
    }
    let per_party = (added[2] - added[1]) / 4;
    eprintln!("the condition adds {added:?} quads for 1, 4 and 8 parties: {per_party} a party");
    assert_eq!(added[1] - added[0], 3 * per_party, "{added:?}");
    assert_eq!(added[2] - added[1], 4 * per_party, "{added:?}");
    assert_eq!(
        smallest_bound(4, 300, true) - smallest_bound(4, 300, false),
        added[1],
        "the filler changes nothing the condition copies"
    );
}

/// ★ A condition past the bound is refused in the ledger's own sentence, which names the bound,
/// never the store's `InvalidArgument` on `content`; nothing is written.
#[test]
fn a_condition_past_the_bound_is_refused_in_the_ledgers_words() {
    let parties = 8;
    let bound = smallest_bound(parties, 0, true) - 1;
    assert!(
        bound >= smallest_bound(parties, 0, false),
        "a plain close of the same item lands at {bound}"
    );
    let store = ledger_of(parties, 0, true);
    let kernel = kernel_over_store(store.clone().with_max_scoped_copy_quads(bound));
    let before = select(
        &kernel,
        "SELECT (COUNT(*) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } }",
    );
    match try_verb(&kernel, Verb::Sink, CLOSE, &[("item", "#1")]) {
        Err(Error::Conflict(why)) => assert_eq!(
            why,
            format!(
                "#1 was not closed: checking its close condition inside the close needs more \
                 than this host's bound of {bound} quads, because its parties and their records \
                 hold more than that. Nothing was written. Ask the host to raise that bound, or \
                 remove the condition under the write grant and check its parties by hand."
            )
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        select(
            &kernel,
            "SELECT (COUNT(*) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } }"
        ),
        before,
        "nothing was written"
    );
}
