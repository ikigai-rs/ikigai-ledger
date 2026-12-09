//! **A close condition with more parties than one check holds** (ledger #4825, the second review
//! of PR 175).
//!
//! The check of a close condition lists the item's parties and their records in its own SPARQL
//! text (`src/condition/missing.rq`), so it grows by about a kilobyte for each party, and the
//! store refuses any text over `ikigai_store::limits::MAX_SPARQL_BYTES` before parsing it. As
//! first built, an item past that answered its own detail, the condition's faces, `met`, an
//! acknowledgment and a close in the store's words (`InvalidArgument` on `query`). The ledger
//! now measures each check before sending it, against `SpaceConfig::condition_query_bytes`
//! (128 KiB by default, at most the store's limit), and a close also its whole update against
//! the store's limit: the detail says the condition cannot be checked, and the rest are refused
//! in the ledger's own sentence, with nothing written.
//!
//! The first two tests lower that bound so a debug build can afford them. The three ignored
//! ones measure, in a release build, the ceiling at the store's limit and at the default bound,
//! and how long a checked close holds the store's write
//! (`cargo test --release --test close_condition_query_bound -- --ignored --nocapture`).

mod common;

use std::sync::Arc;

use common::*;
use ikigai_core::{Capability, Error, Fallback, Kernel, Space, Verb};
use ikigai_ledger::condition::{self, shipped_evidence_kinds, Lists};
use ikigai_ledger::SpaceConfig;
use ikigai_store::DurableStore;

const LIVE: &str = "urn:iki:ledger:graph:default";
const CLOSE: &str = "urn:iki:ledger:close";
const ACK: &str = "urn:iki:ledger:acknowledgment";
const OWNER: &str = "urn:iki:host:gonk:client:owner";
const PULL: &str = "https://github.com/acme/web/pull/14";
const RUN: &str = "https://github.com/acme/web/actions/runs/77";

/// One requirement over the item's children, each closed done with a pull request and a CI run,
/// and the owner's sign-off.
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

fn kernel_with(store: DurableStore, query_bytes: Option<usize>) -> Kernel {
    let mut config = SpaceConfig::default().evidence_kinds(shipped_evidence_kinds());
    if let Some(bytes) = query_bytes {
        config = config.condition_query_bytes(bytes);
    }
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(config)) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
}

fn owner() -> Capability {
    let mut scopes: Vec<String> = ["read", "claim", "comment"]
        .iter()
        .map(|verb| format!("urn:cap:ledger:{verb}:default"))
        .collect();
    scopes.push(graph_read("default"));
    scopes.push(graph_write("default"));
    Capability::scoped(scopes).with_principal(OWNER).unwrap()
}

/// File a governed item with `parties` children, each closed done with its evidence, and the
/// owner's sign-off made: the condition holds. Its number, as `#N`.
fn governed(kernel: &Kernel, parties: usize) -> String {
    let parent = append(kernel, "Governed", &[]);
    for n in 0..parties {
        let child = append(kernel, &format!("Child {n} of {parent}"), &[]);
        sink(
            kernel,
            "urn:iki:ledger:link",
            &[("item", &child), ("content", &parent), ("type", "parent")],
        );
        sink(
            kernel,
            CLOSE,
            &[("item", &child), ("evidence", &format!("{PULL} {RUN}"))],
        );
    }
    sink(kernel, &condition_iri(&parent), &[("content", PER_PARTY)]);
    try_as(
        kernel,
        &owner(),
        Verb::Sink,
        ACK,
        &[("item", &parent), ("requirement", "2"), ("evidence", RUN)],
    )
    .expect("the sign-off");
    parent
}

fn condition_iri(short: &str) -> String {
    format!(
        "urn:iki:ledger:item:{}:condition",
        short.trim_start_matches('#')
    )
}

fn item_iri(kernel: &Kernel, short: &str) -> String {
    let found: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &format!(
            "SELECT ?i WHERE {{ GRAPH <{LIVE}> {{ ?i <https://ikigai-rs.dev/ns/ledger#number> {} }} }}",
            short.trim_start_matches('#')
        ),
    ))
    .unwrap();
    found["results"]["bindings"][0]["i"]["value"]
        .as_str()
        .expect("the item's IRI")
        .to_string()
}

/// The bytes of the check the ledger would send for `short` now: `lists.rq`, run as published,
/// and `missing.rq` filled from its answer.
fn check_bytes(kernel: &Kernel, short: &str) -> usize {
    let item = item_iri(kernel, short);
    let found: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &condition::lists_query(LIVE, &item).unwrap(),
    ))
    .unwrap();
    let mut lists = Lists::default();
    for row in found["results"]["bindings"].as_array().unwrap() {
        lists
            .push(
                row["list"]["value"].as_str().unwrap(),
                row["iri"]["value"].as_str().unwrap(),
            )
            .unwrap();
    }
    condition::missing_query(LIVE, &item, &shipped_evidence_kinds(), &lists)
        .unwrap()
        .len()
}

fn count_quads(kernel: &Kernel) -> String {
    select(
        kernel,
        "SELECT (COUNT(*) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } }",
    )
}

/// The lowered bound, in bytes: past the check of an item with [`BIG`] parties, and room for the
/// check of an item with 1 party (the close's own operations, about 36 KB of its update, are
/// not counted against it, so a close agrees with `met`).
const BOUND: usize = 61_000;

/// Parties past [`BOUND`].
const BIG: usize = 48;

/// [`BOUND`] lets a check of `fits` bytes through, and refuses a check of `over` bytes.
fn a_bound_between(fits: usize, over: usize) {
    assert!(
        fits <= BOUND && over > BOUND,
        "the bound {BOUND} no longer falls between {fits} and {over} bytes: change it"
    );
}

/// The sentence every refusal shares, for `linked` items under `bound`.
fn because(linked: usize, bound: usize) -> String {
    format!(
        "the {linked} items linked to it and their records are more than one check holds within \
         this host's bound of {bound} bytes of SPARQL"
    )
}

const REMEDY: &str = "Unlink the items that are not its parties, or remove the condition under \
                      the write grant and check its parties by hand.";

/// ★ An item with more parties than one check holds: its detail renders and says so, and its
/// condition's faces, `met`, an acknowledgment and its close are refused in the ledger's own
/// sentence, never the store's, with nothing written. Declare, remove and the doctor still
/// land. A small item under the same bound is checked and closes.
#[test]
fn a_condition_past_the_query_bound_answers_in_the_ledgers_words() {
    const SMALL: usize = 1;
    let store = DurableStore::in_memory().expect("an in-memory store");
    // Every space over the store is bound before its first read, so the bound is fixed first:
    // [`a_bound_between`] says it falls between these two items' checks.
    let bound = BOUND;
    let setup = kernel_with(store.clone(), None);
    let kernel = kernel_with(store, Some(bound));
    let big = governed(&setup, BIG);
    let small = governed(&setup, SMALL);
    let (big_bytes, small_bytes) = (check_bytes(&setup, &big), check_bytes(&setup, &small));
    eprintln!("the check is {small_bytes} bytes for {SMALL} party, {big_bytes} for {BIG}");
    a_bound_between(small_bytes, big_bytes);
    let short = big.as_str();
    let resource = condition_iri(short);

    // The detail renders, and says the condition cannot be checked.
    let detail = source(
        &kernel,
        &format!("urn:iki:ledger:item:{}", &short[1..]),
        &[],
    );
    let line = format!(
        "close condition: cannot be checked, because {}; see {resource}\n",
        because(BIG, bound)
    );
    assert!(detail.contains(&line), "{detail}");
    let json: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        &format!("urn:iki:ledger:item:{}", &short[1..]),
        &[("as", "application/json")],
    ))
    .unwrap();
    assert_eq!(
        json["conditions"]["close"],
        serde_json::json!({
            "met": false,
            "unchecked": format!("cannot be checked, because {}", because(BIG, bound)),
        })
    );

    let read = format!(
        "{short}'s close condition cannot be checked: {}. {REMEDY}",
        because(BIG, bound)
    );
    for face in ["text/plain", "application/json", "text/turtle"] {
        match try_verb(
            &kernel,
            Verb::Source,
            &condition_iri(short),
            &[("as", face)],
        ) {
            Err(Error::Conflict(said)) => assert_eq!(said, read, "{face}"),
            other => panic!("the condition's {face} face: {other:?}"),
        }
    }
    match try_verb(
        &kernel,
        Verb::Exists,
        &format!("{}:use:close:met", condition_iri(short)),
        &[],
    ) {
        Err(Error::Conflict(said)) => assert_eq!(said, read),
        other => panic!("met: {other:?}"),
    }

    let before = count_quads(&kernel);
    match try_as(
        &kernel,
        &owner(),
        Verb::Sink,
        ACK,
        &[("item", short), ("requirement", "2"), ("evidence", RUN)],
    ) {
        Err(Error::Conflict(said)) => assert_eq!(
            said,
            format!(
                "The acknowledgment on {short} was not recorded: its close condition cannot be \
                 checked, because {}. Nothing was written. {REMEDY}",
                because(BIG, bound)
            )
        ),
        other => panic!("an acknowledgment: {other:?}"),
    }
    assert_eq!(
        count_quads(&kernel),
        before,
        "the acknowledgment wrote nothing"
    );
    let close = format!(
        "{short} was not closed: its close condition cannot be checked, because {}. Nothing was \
         written. {REMEDY}",
        because(BIG, bound)
    );
    for args in [
        vec![("item", short)],
        vec![("item", short), ("override", "shipped by hand")],
    ] {
        match try_verb(&kernel, Verb::Sink, CLOSE, &args) {
            Err(Error::Conflict(said)) => assert_eq!(said, close, "{args:?}"),
            other => panic!("the close {args:?}: {other:?}"),
        }
    }
    assert_eq!(count_quads(&kernel), before, "the close wrote nothing");

    // The doctor still lands, and finds nothing wrong with an open item.
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    assert!(
        doctor.starts_with("doctor: default (lifecycle kata-flight): no problems\n"),
        "{doctor}"
    );

    // The small item, under the same bound: checked, met, and closed.
    assert_eq!(
        ok(
            &kernel,
            Verb::Exists,
            &format!("{}:use:close:met", condition_iri(&small)),
            &[]
        ),
        "true\n"
    );
    let closed = sink(&kernel, CLOSE, &[("item", &small)]);
    assert!(
        closed.starts_with(&format!("closed {small} (done)")),
        "{closed}"
    );

    // Declare and remove still land on the big item; with no condition, its close is free.
    let declared = sink(&kernel, &condition_iri(short), &[("content", PER_PARTY)]);
    assert!(
        declared.starts_with(&format!("declared a close condition on {short}")),
        "{declared}"
    );
    let removed = delete(&kernel, &condition_iri(short), &[]);
    assert!(
        removed.starts_with(&format!("removed the close condition from {short}")),
        "{removed}"
    );
    let closed = sink(&kernel, CLOSE, &[("item", short)]);
    assert!(
        closed.starts_with(&format!("closed {short} (done)")),
        "{closed}"
    );
}

/// ★ The doctor names an item closed while its condition could not be checked (as an older
/// writer closes one), in the ledger's words.
#[test]
fn the_doctor_names_a_close_it_could_not_check() {
    let store = DurableStore::in_memory().expect("an in-memory store");
    let bound = BOUND;
    let setup = kernel_with(store.clone(), None);
    let kernel = kernel_with(store, Some(bound));
    let big = governed(&setup, BIG);
    a_bound_between(0, check_bytes(&setup, &big));
    // Closed as an older release closes: the condition is not read at all.
    sink(
        &setup,
        "urn:iki:store:graph-update",
        &[
            ("graph", LIVE),
            (
                "content",
                &format!(
                    "DELETE {{ GRAPH <{LIVE}> {{ <{item}> <https://ikigai-rs.dev/ns/ledger#status> ?s }} }} \
                     INSERT {{ GRAPH <{LIVE}> {{ <{item}> <https://ikigai-rs.dev/ns/ledger#status> \
                       <https://ikigai-rs.dev/ns/ledger#closed> ; \
                       <https://ikigai-rs.dev/ns/ledger#closedReason> \
                       <https://ikigai-rs.dev/ns/ledger#done> }} }} \
                     WHERE {{ GRAPH <{LIVE}> {{ <{item}> <https://ikigai-rs.dev/ns/ledger#status> ?s }} }}",
                    item = item_iri(&setup, &big)
                ),
            ),
        ],
    );
    let doctor = source(&kernel, "urn:iki:ledger:doctor", &[]);
    let said = format!(
        "{big} closed with its condition unmet: its close condition cannot be checked, because \
         {}.",
        because(BIG, bound)
    );
    assert!(doctor.contains(&said), "{doctor}");
}

/// The ceiling under `bound` (the default when `None`): one item gains parties, each closed done
/// with a pull request and a CI run, and from `from` on, every `step` parties, its close is tried
/// (and reopened when it lands) and `met` is asked, until both are refused in the ledger's
/// sentence. It prints each step: the parties, the bytes of the check and how long the close
/// held. The last count at which the close lands and `met` answers, in that order.
fn ceiling(bound: Option<usize>, from: usize, step: usize) -> (usize, usize) {
    let kernel = kernel_with(DurableStore::in_memory().unwrap(), bound);
    let parent = governed(&kernel, 0);
    let met_iri = format!("{}:use:close:met", condition_iri(&parent));
    let mut close_ceiling = None;
    for n in 1..=2_000 {
        add_party(&kernel, &parent, n);
        if n < from || n % step != 0 {
            continue;
        }
        let bytes = check_bytes(&kernel, &parent);
        if close_ceiling.is_none() {
            let started = std::time::Instant::now();
            let closed = try_verb(&kernel, Verb::Sink, CLOSE, &[("item", &parent)]);
            let held = started.elapsed();
            eprintln!("{n} parties, a check of {bytes} bytes: the close {closed:?} in {held:?}");
            match closed {
                Ok(_) => {
                    sink(&kernel, "urn:iki:ledger:reopen", &[("item", &parent)]);
                }
                Err(Error::Conflict(said)) => {
                    assert!(said.contains("cannot be checked"), "{said}");
                    assert!(n > from, "the close is refused at {from}: start lower");
                    close_ceiling = Some(n - step);
                }
                Err(other) => panic!("the store's words at {n} parties: {other:?}"),
            }
        }
        match try_verb(&kernel, Verb::Exists, &met_iri, &[]) {
            Ok(said) => eprintln!("{n} parties: met answers {said:?}"),
            Err(Error::Conflict(said)) => {
                assert!(said.contains("cannot be checked"), "{said}");
                let found = (close_ceiling.expect("the close is refused first"), n - step);
                eprintln!(
                    "the close lands up to {} parties and met answers up to {}",
                    found.0, found.1
                );
                return found;
            }
            Err(other) => panic!("the store's words at {n} parties: {other:?}"),
        }
    }
    panic!("no ceiling under 2,000 parties");
}

/// ★ **The ceiling at the store's limit** (`MAX_SPARQL_BYTES`, 1,048,576), every 10 parties
/// from 1,000. Measured 2026-12-09: the close and `met` land at 1,100 parties and are refused
/// at 1,110 in the ledger's sentence, never the store's; the close held 18 s to 71 s from 1,000
/// parties on. Too slow for a debug build:
/// `cargo test --release --test close_condition_query_bound -- --ignored --nocapture`.
#[test]
#[ignore = "builds about 1,100 parties; run it in a release build"]
fn the_party_ceiling_at_the_store_limit() {
    let (close, met) = ceiling(Some(ikigai_store::limits::MAX_SPARQL_BYTES), 1_000, 10);
    assert!(close >= 1_000 && met >= 1_000, "{close} {met}");
}

/// ★ **The ceiling at the default bound** (`condition::DEFAULT_QUERY_BYTES`, 128 KiB), party by
/// party from 100. Measured 2026-12-09: the close and `met` land at 120 parties and are refused at
/// 121 in the ledger's sentence; the close held about 0.55 s at 120.
#[test]
#[ignore = "builds about 120 parties and closes each; run it in a release build"]
fn the_party_ceiling_at_the_default_bound() {
    let (close, met) = ceiling(None, 100, 1);
    assert!(close >= 100 && met >= 100, "{close} {met}");
}

/// One more child of `parent`, closed done with a pull request and a CI run.
fn add_party(kernel: &Kernel, parent: &str, n: usize) {
    let child = append(kernel, &format!("Child {n}"), &[]);
    sink(
        kernel,
        "urn:iki:ledger:link",
        &[("item", &child), ("content", parent), ("type", "parent")],
    );
    sink(
        kernel,
        CLOSE,
        &[("item", &child), ("evidence", &format!("{PULL} {RUN}"))],
    );
}

/// ★ **How long a checked close holds the store's write**, by parties, in a release build: the
/// close is timed (and reopened) at each count of `TIMED`, at the store's own limit as the bound
/// (the default bound refuses a close past about 120 parties). What the default bound was chosen
/// on. Measured 2026-12-09 in two runs, so noisy (first run, then second): 0.03 s and 0.08 s at
/// 25 parties, 0.07 s and 0.15 s at 50, 0.12 s and 0.43 s at 100, 0.6 s and 1.6 s at 200, 1.6 s
/// and 3.3 s at 300, 2.1 s and 5.7 s at 400, and 4.4 s and 6.2 s at 600 (the hub measured 6.1 s
/// at 600); and 7 s to 19 s from 1,000 on (`the_party_ceiling_at_the_store_limit`).
/// `cargo test --release --test close_condition_query_bound -- --ignored --nocapture`.
#[test]
#[ignore = "builds 600 parties; run it in a release build"]
fn the_close_hold_by_parties() {
    const TIMED: [usize; 7] = [25, 50, 100, 200, 300, 400, 600];
    // The store's own limit: the default bound refuses a close past about 120 parties.
    let kernel = kernel_with(
        DurableStore::in_memory().unwrap(),
        Some(ikigai_store::limits::MAX_SPARQL_BYTES),
    );
    let parent = governed(&kernel, 0);
    for n in 1..=TIMED[TIMED.len() - 1] {
        add_party(&kernel, &parent, n);
        if !TIMED.contains(&n) {
            continue;
        }
        let bytes = check_bytes(&kernel, &parent);
        let started = std::time::Instant::now();
        let closed = try_verb(&kernel, Verb::Sink, CLOSE, &[("item", &parent)]);
        let held = started.elapsed();
        eprintln!("{n} parties, a check of {bytes} bytes: the close {closed:?} in {held:?}");
        closed.expect("a close under the ceiling");
        sink(&kernel, "urn:iki:ledger:reopen", &[("item", &parent)]);
    }
}

/// ★ **An acknowledgment at the store's limit**, by parties: each is timed with `met`, and
/// whether the ledger wrote it before the store's time budget refused the read after it
/// (the quads before and after).
/// `cargo test --release --test close_condition_query_bound the_acknowledgment_at_the_store_limit -- --ignored --nocapture`.
#[test]
#[ignore = "builds about 1,100 parties; run it in a release build"]
fn the_acknowledgment_at_the_store_limit() {
    let kernel = kernel_with(
        DurableStore::in_memory().unwrap(),
        Some(ikigai_store::limits::MAX_SPARQL_BYTES),
    );
    let parent = governed(&kernel, 0);
    let met_iri = format!("{}:use:close:met", condition_iri(&parent));
    for n in 1..=1_100 {
        add_party(&kernel, &parent, n);
        if n < 1_000 || n % 10 != 0 {
            continue;
        }
        let started = std::time::Instant::now();
        let met = try_verb(&kernel, Verb::Exists, &met_iri, &[]);
        let met_took = started.elapsed();
        let quads = count_quads(&kernel);
        let started = std::time::Instant::now();
        let acked = try_as(
            &kernel,
            &owner(),
            Verb::Sink,
            ACK,
            &[("item", &parent), ("requirement", "2"), ("evidence", RUN)],
        );
        eprintln!(
            "{n} parties: met {met:?} in {met_took:?}; the acknowledgment {:?} in {:?}, quads {} -> {}",
            acked.as_ref().map(|_| "landed").map_err(|e| format!("{e:?}")),
            started.elapsed(),
            quads.replace('\n', ""),
            count_quads(&kernel).replace('\n', "")
        );
    }
}
