//! **A guarded delete that misses leaves its archive** (ledger #5526).
//!
//! A delete with a guard (`if_digest`) archives the item in the deleted graph and then commits
//! in the live graph. Through 0.28.6, when an edit made that commit match nothing and the
//! guard no longer held, the delete took its archive back: it removed the rows it wrote. That
//! removal was a write of its own, after the read that decided it, so an unguarded delete
//! could archive the same rows, commit and answer "recoverable" in between, and then lose
//! most of them, a comment included, from both graphs.
//!
//! The order is forced: the store is wrapped so that the edit runs just before the guarded
//! delete's commit, and the whole unguarded delete just before the guarded delete's next
//! removal from the deleted graph.

mod common;

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use common::*;
use futures::executor::block_on;
use ikigai_core::{
    ArgRef, Capability, Endpoint, Error, Fallback, Invocation, Iri, Kernel, Representation,
    Request, Resolution, Result, Scope, Space, Verb,
};
use ikigai_store::DurableStore;

const LIVE: &str = "urn:iki:ledger:graph:default";
const DELETED: &str = "urn:iki:ledger:graph:default:deleted";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const ITEM: &str = "urn:iki:ledger:item:1";

/// Which store update a step runs before.
#[derive(Clone, Copy)]
enum Before {
    /// The guarded delete's commit: a live-graph update that holds its marker.
    GuardedCommit,
    /// The next removal of data from the deleted graph.
    DeletedRemoval,
}

impl Before {
    fn matches(self, graph: &str, update: &str) -> bool {
        match self {
            Before::GuardedCommit => graph == LIVE && update.contains("conditionHeld"),
            Before::DeletedRemoval => graph == DELETED && update.contains("DELETE DATA"),
        }
    }
}

/// Requests to run, in order, each once, just before the store update it names. Before the
/// unguarded delete runs, the item's rows in the live graph are read, so the test knows
/// what it moved.
#[derive(Default)]
struct Schedule {
    steps: Mutex<VecDeque<(Before, Request)>>,
    answers: Mutex<Vec<String>>,
    live_before_second: Mutex<Option<BTreeSet<String>>>,
    item: Mutex<String>,
    /// How many removals from the deleted graph the store was asked for.
    removals: Mutex<usize>,
}

struct Interleave {
    inner: Arc<dyn Space>,
    kernel: Arc<OnceLock<Kernel>>,
    schedule: Arc<Schedule>,
}

struct Held {
    inner: Arc<dyn Endpoint>,
    kernel: Arc<OnceLock<Kernel>>,
    schedule: Arc<Schedule>,
}

impl Space for Interleave {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let (kernel, schedule) = (Arc::clone(&self.kernel), Arc::clone(&self.schedule));
        self.inner
            .resolve(request, scope)
            .map_endpoint(move |inner| {
                Arc::new(Held {
                    inner,
                    kernel,
                    schedule,
                }) as Arc<dyn Endpoint>
            })
    }
}

#[async_trait]
impl Endpoint for Held {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        if inv.request.target.as_str() == "urn:iki:store:graph-update" {
            let graph = inv.inline_str("graph").unwrap_or_default().to_string();
            let update = inv.inline_str("content").unwrap_or_default().to_string();
            if Before::DeletedRemoval.matches(&graph, &update) {
                *self.schedule.removals.lock().unwrap() += 1;
            }
            let step = {
                let mut steps = self.schedule.steps.lock().unwrap();
                match steps.front() {
                    Some((before, _)) if before.matches(&graph, &update) => steps.pop_front(),
                    _ => None,
                }
            };
            if let Some((before, request)) = step {
                let kernel = self.kernel.get().expect("the kernel is set");
                if matches!(before, Before::DeletedRemoval) {
                    let item = self.schedule.item.lock().unwrap().clone();
                    let rows = quads(kernel, LIVE, &item).await;
                    *self.schedule.live_before_second.lock().unwrap() = Some(rows);
                }
                let answer = kernel.issue(request, &Capability::root()).await?;
                self.schedule
                    .answers
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&answer.bytes).into_owned());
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

fn scheduled() -> (Arc<OnceLock<Kernel>>, Arc<Schedule>) {
    let cell = Arc::new(OnceLock::new());
    let schedule = Arc::new(Schedule::default());
    let store = Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(Interleave {
            inner: store,
            kernel: Arc::clone(&cell),
            schedule: Arc::clone(&schedule),
        }) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default()));
    assert!(cell.set(kernel).is_ok());
    (cell, schedule)
}

fn request(verb: Verb, iri: &str, args: &[(&str, &str)]) -> Request {
    args.iter().fold(
        Request::new(verb, Iri::parse(iri).expect("a test IRI")),
        |r, (name, value)| r.with_arg(*name, ArgRef::Inline(value.as_bytes().to_vec())),
    )
}

/// The item's rows in `graph`, and its dependents' (anything `onItem` it): what a delete
/// moves. One line per row, `s p o` as the store names them.
async fn quads(kernel: &Kernel, graph: &str, item: &str) -> BTreeSet<String> {
    let query = format!(
        "SELECT ?s ?p ?o WHERE {{ GRAPH <{graph}> {{ \
         {{ <{item}> ?p ?o BIND(<{item}> AS ?s) }} UNION {{ ?s <{NS}onItem> <{item}> . ?s ?p ?o }} \
         }} }}"
    );
    let answer = kernel
        .issue(
            request(Verb::Source, "urn:iki:store:select", &[("query", &query)]),
            &Capability::root(),
        )
        .await
        .expect("the store answers");
    let json: serde_json::Value = serde_json::from_slice(&answer.bytes).unwrap();
    json["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            ["s", "p", "o"]
                .map(|v| row[v]["value"].as_str().unwrap_or_default().to_string())
                .join(" ")
        })
        .collect()
}

fn digest(kernel: &Kernel) -> String {
    let face: serde_json::Value =
        serde_json::from_str(&source(kernel, ITEM, &[("as", "application/json")])).unwrap();
    face["item"]["digest"].as_str().unwrap().to_string()
}

/// What [`race`] answers.
struct Race {
    cell: Arc<OnceLock<Kernel>>,
    item: String,
    guarded: std::result::Result<Representation, Error>,
    second: String,
    moved: BTreeSet<String>,
    removals: usize,
}

/// The guarded delete A reads the item and archives it; an edit lands before A's commit, so
/// that commit matches nothing; then, just before A takes anything out of the deleted graph,
/// the unguarded delete B runs whole and answers "recoverable". Sets up and runs that order,
/// and answers the kernel, the item, A's result, B's answer, the rows B saw live and how
/// many removals from the deleted graph the store was asked for.
fn race() -> Race {
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "the title before", &[]);
    *schedule.item.lock().unwrap() = item.clone();
    sink(
        kernel,
        "urn:iki:ledger:comment",
        &[("item", "#1"), ("content", "a comment on it")],
    );
    let guard = digest(kernel);
    *schedule.steps.lock().unwrap() = VecDeque::from([
        (
            Before::GuardedCommit,
            request(Verb::Sink, ITEM, &[("content", "the title after")]),
        ),
        (
            Before::DeletedRemoval,
            request(Verb::Delete, ITEM, &[("reason", "unguarded")]),
        ),
    ]);
    let guarded = block_on(kernel.issue(
        request(
            Verb::Delete,
            ITEM,
            &[("reason", "guarded"), ("if_digest", &guard)],
        ),
        &Capability::root(),
    ));
    // The guarded delete's last write to the store, if it is a removal from the deleted
    // graph, is where the unguarded delete runs: through 0.28.6 that was the take-back. A
    // guarded delete that writes nothing after its commit leaves nothing to run before, and
    // the unguarded delete runs once it answered.
    let removals = *schedule.removals.lock().unwrap();
    let late = schedule.steps.lock().unwrap().pop_front();
    if let Some((_, unguarded)) = late {
        let rows = block_on(quads(kernel, LIVE, &item));
        *schedule.live_before_second.lock().unwrap() = Some(rows);
        let answer = block_on(kernel.issue(unguarded, &Capability::root())).unwrap();
        schedule
            .answers
            .lock()
            .unwrap()
            .push(String::from_utf8_lossy(&answer.bytes).into_owned());
    }
    let answers = schedule.answers.lock().unwrap().clone();
    assert!(answers[0].starts_with("updated #1"), "{answers:?}");
    assert_eq!(answers.len(), 2, "{answers:?}");
    let second = answers[1].clone();
    let live = schedule.live_before_second.lock().unwrap().take().unwrap();
    drop(answers);
    Race {
        cell,
        item,
        guarded,
        second,
        moved: live,
        removals,
    }
}

/// ★ Deliverable 1: every row the unguarded delete said was recoverable is in the deleted
/// graph after both deletes answered. On 0.28.6 the guarded delete's take-back removed the
/// rows both deletes archived, the comment among them.
#[test]
fn a_guarded_delete_that_misses_keeps_what_another_delete_archived() {
    let Race {
        cell,
        item,
        guarded,
        second,
        moved,
        removals,
    } = race();
    let kernel = cell.get().unwrap();
    // It missed: a conflict, or no item, since the other delete committed first.
    assert!(
        matches!(&guarded, Err(Error::Conflict(_) | Error::NotFound(_))),
        "the guarded delete missed: {:?}",
        guarded.map(|r| String::from_utf8_lossy(&r.bytes).into_owned())
    );
    assert!(
        second.starts_with("deleted #1 ") && second.contains("recoverable"),
        "{second}"
    );
    let count: usize = second
        .split("quad(s) moved")
        .next()
        .and_then(|head| head.split_whitespace().last())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("a count in {second:?}"));
    assert!(moved.iter().any(|row| row.contains("a comment on it")));
    assert!(
        moved.len() <= count,
        "{} rows seen, {count} moved",
        moved.len()
    );
    let archived = block_on(quads(kernel, DELETED, &item));
    let lost: Vec<&String> = moved.difference(&archived).collect();
    assert!(
        lost.is_empty(),
        "{} of the {} rows the unguarded delete moved are not in the deleted graph \
         (it answered {second:?}): {lost:#?}",
        lost.len(),
        moved.len()
    );
    assert!(block_on(quads(kernel, LIVE, &item)).is_empty());
    assert_eq!(
        removals, 0,
        "the guarded delete that missed removed from the deleted graph"
    );
}

/// ★ Deliverable 3: what stays behind. The guarded delete's archive of the rows the edit took
/// away (the title before) stays in the deleted graph beside the item's last version; a purge
/// of the item leaves none of it.
#[test]
fn rows_edited_away_stay_in_the_deleted_graph_until_a_purge() {
    let Race { cell, item, .. } = race();
    let kernel = cell.get().unwrap();
    let archived = block_on(quads(kernel, DELETED, &item));
    assert!(
        archived.iter().any(|row| row.contains("the title before")),
        "{archived:#?}"
    );
    assert!(archived.iter().any(|row| row.contains("the title after")));
    let answer = delete(
        kernel,
        "urn:iki:ledger:purge",
        &[("content", "#1"), ("reason", "a pasted secret")],
    );
    assert!(
        answer.contains("purged") || answer.contains("destroyed"),
        "{answer}"
    );
    let left = block_on(quads(kernel, DELETED, &item));
    assert!(left.is_empty(), "{left:#?}");
    let everywhere = select(
        kernel,
        "SELECT ?g WHERE { GRAPH ?g { ?s ?p ?o FILTER(isLiteral(?o) && \
         (CONTAINS(STR(?o), \"the title before\") || CONTAINS(STR(?o), \"a comment on it\"))) } }",
    );
    assert!(!everywhere.contains("urn:iki:ledger:graph"), "{everywhere}");
}

/// A guarded delete that misses with no other delete about leaves its archive too, and no
/// reader shows it: the item reads as it was edited, and a later delete answers for its own
/// rows.
#[test]
fn a_missed_guarded_delete_leaves_a_live_item_that_reads_whole() {
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "the title before", &[]);
    let guard = digest(kernel);
    *schedule.steps.lock().unwrap() = VecDeque::from([(
        Before::GuardedCommit,
        request(Verb::Sink, ITEM, &[("content", "the title after")]),
    )]);
    let guarded = try_verb(kernel, Verb::Delete, ITEM, &[("if_digest", &guard)]);
    assert!(matches!(&guarded, Err(Error::Conflict(_))), "{guarded:?}");
    let face = source(kernel, ITEM, &[]);
    assert!(face.contains("the title after"), "{face}");
    assert!(!face.contains("the title before"), "{face}");
    assert!(block_on(quads(kernel, DELETED, &item))
        .iter()
        .any(|row| row.contains("the title before")));
    let answer = delete(kernel, ITEM, &[]);
    assert!(answer.starts_with("deleted #1 "), "{answer}");
}
