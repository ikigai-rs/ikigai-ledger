//! **An item whose text passes the store's 16 MiB answer is deleted and purged** (ledger #5527).
//!
//! The store refuses an answer over 16 MiB to any caller without `urn:cap:store:answer:*`.
//! Through 0.28.6, and after ledger #5513, a delete and a purge read every row of the item in
//! one `SELECT`, so an item with twenty comments of 900 KB (18 MB) could not be deleted or
//! purged by a caller holding the grants `README.md` publishes: the read was refused and the
//! item stayed whole, a pasted secret in it included. Now the rows are read in parts, each
//! under the bound, in the order of their subjects; and a purge of what a delete archived counts
//! the archive instead of reading it.
//!
//! Each test here ran under exactly the published grants, and failed before the fix with the
//! store's refusal of the answer (`query`).

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use common::*;
use futures::executor::block_on;
use ikigai_core::{
    ArgRef, Capability, Endpoint, Fallback, Invocation, Iri, Kernel, Representation, Request,
    Resolution, Result, Scope, Space, Verb,
};
use ikigai_store::{DurableStore, TimeBudget};

const LEDGER: &str = "default";
const LIVE: &str = "urn:iki:ledger:graph:default";
const GRAVEYARD: &str = "urn:iki:ledger:graph:default:deleted";
const SESSIONS: &str = "urn:iki:ledger:graph:default:session";
const SECRET: &str = "token ghp_0123456789abcdef pasted by mistake";

/// A store with a minute for one request instead of 5 seconds: a debug build on a busy machine
/// has gone over 5 seconds on 18 MB, and these tests are about size, not time.
fn roomy_store() -> DurableStore {
    DurableStore::in_memory()
        .expect("an in-memory store")
        .with_time_budget(TimeBudget::new(Duration::from_secs(60)))
}

/// The grants `README.md` publishes for one ledger, and nothing else: no
/// `urn:cap:store:answer:*`, the grant that would lift the store's 16 MiB answer bound.
fn published_grants() -> Capability {
    Capability::scoped([
        format!("urn:cap:ledger:read:{LEDGER}"),
        format!("urn:cap:ledger:write:{LEDGER}"),
        format!("urn:cap:ledger:delete:{LEDGER}"),
        format!("urn:cap:ledger:purge:{LEDGER}"),
        graph_read(LEDGER),
        graph_write(LEDGER),
        graveyard_write(LEDGER),
        graveyard_read(LEDGER),
        session_read(LEDGER),
        session_write(LEDGER),
    ])
}

/// An item with twenty comments of 900 KB, the first one holding the secret. Answers its
/// `#N` and its IRI.
fn item_past_the_answer(kernel: &ikigai_core::Kernel, title: &str) -> (String, String) {
    let iri = append_iri(kernel, title, &[]);
    let number = format!("#{}", iri_number(kernel, &iri));
    for k in 0..20 {
        let text = if k == 0 {
            format!("{SECRET} {}", "s".repeat(900_000))
        } else {
            format!("comment {k} {}", "x".repeat(900_000))
        };
        sink(
            kernel,
            "urn:iki:ledger:comment",
            &[("item", &number), ("content", &text)],
        );
    }
    (number, iri)
}

/// The number of an item, from the live graph.
fn iri_number(kernel: &ikigai_core::Kernel, iri: &str) -> String {
    let answer = select(
        kernel,
        &format!(
            "SELECT ?n WHERE {{ GRAPH <{LIVE}> {{ <{iri}> \
             <https://ikigai-rs.dev/ns/ledger#number> ?n }} }}"
        ),
    );
    let json: serde_json::Value = serde_json::from_str(&answer).expect("JSON");
    json["results"]["bindings"][0]["n"]["value"]
        .as_str()
        .expect("the item has a number")
        .to_string()
}

/// How many quads `graph` holds whose subject is `item` or hangs off it by `onItem`.
fn quads_in(kernel: &ikigai_core::Kernel, graph: &str, item: &str) -> u64 {
    let answer = select(
        kernel,
        &format!(
            "SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{graph}> {{ ?s ?p ?o \
             FILTER(?s = <{item}> || EXISTS {{ ?s <https://ikigai-rs.dev/ns/ledger#onItem> \
             <{item}> }}) }} }}"
        ),
    );
    let json: serde_json::Value = serde_json::from_str(&answer).expect("JSON");
    json["results"]["bindings"][0]["n"]["value"]
        .as_str()
        .expect("a count")
        .parse()
        .expect("a number")
}

/// Whether any graph still holds the secret.
fn secret_anywhere(kernel: &ikigai_core::Kernel) -> bool {
    let answer = select(
        kernel,
        &format!(
            "ASK {{ GRAPH ?g {{ ?s ?p ?o FILTER(isLITERAL(?o) && \
             STRSTARTS(STR(?o), \"{SECRET}\")) }} }}"
        ),
    );
    answer.contains("true")
}

/// ★ The reproduction for a delete, and then for a purge of what it archived: 18 MB of
/// comments, under the published grants.
#[test]
fn an_item_with_twenty_comments_of_900_kb_is_deleted_then_purged_under_the_published_grants() {
    let kernel = kernel_over(roomy_store());
    let (number, iri) = item_past_the_answer(&kernel, "Twenty long comments");
    let before = quads_in(&kernel, LIVE, &iri);
    assert!(before > 20, "{before}");
    let grants = published_grants();

    let answer = try_as(
        &kernel,
        &grants,
        Verb::Delete,
        &format!("urn:iki:ledger:item:{}", &number[1..]),
        &[],
    )
    .unwrap_or_else(|e| panic!("delete of an item past 16 MiB: {e}"));
    assert!(answer.contains("deleted"), "{answer}");
    assert!(
        answer.contains(&format!("{before} quad(s) moved")),
        "{answer}"
    );
    assert_eq!(
        quads_in(&kernel, LIVE, &iri),
        0,
        "nothing of it is left live"
    );
    assert_eq!(
        quads_in(&kernel, GRAVEYARD, &iri),
        before,
        "all of it is archived"
    );

    let answer = try_as(
        &kernel,
        &grants,
        Verb::Delete,
        "urn:iki:ledger:purge",
        &[("content", &number)],
    )
    .unwrap_or_else(|e| panic!("purge of a deleted item past 16 MiB: {e}"));
    assert!(answer.contains("(deleted earlier)"), "{answer}");
    assert!(
        answer.contains(&format!("{before} archived quad(s) destroyed")),
        "{answer}"
    );
    assert_eq!(quads_in(&kernel, GRAVEYARD, &iri), 0);
    assert!(!secret_anywhere(&kernel), "the secret is gone");
}

/// ★ The reproduction for a purge of a live item: 18 MB of comments, under the published
/// grants.
#[test]
fn a_live_item_with_twenty_comments_of_900_kb_is_purged_under_the_published_grants() {
    let kernel = kernel_over(roomy_store());
    append(&kernel, "A neighbor that stays", &[]);
    let (number, iri) = item_past_the_answer(&kernel, "Twenty long comments");
    let before = quads_in(&kernel, LIVE, &iri);

    let answer = try_as(
        &kernel,
        &published_grants(),
        Verb::Delete,
        "urn:iki:ledger:purge",
        &[("content", &number)],
    )
    .unwrap_or_else(|e| panic!("purge of a live item past 16 MiB: {e}"));
    assert!(
        answer.contains(&format!("{before} quad(s) destroyed")),
        "{answer}"
    );
    assert_eq!(quads_in(&kernel, LIVE, &iri), 0);
    assert_eq!(quads_in(&kernel, GRAVEYARD, &iri), 0);
    assert!(!secret_anywhere(&kernel), "the secret is gone");
    assert!(source(&kernel, "urn:iki:ledger:item:1", &[]).contains("A neighbor that stays"));
}

/// A store whose reads and writes pass through a hook: `before_part` runs once, under root,
/// just before the first read of a part that is not the first one (its filter has a lower
/// end), and `commits` counts a recoverable delete's commits.
#[derive(Default)]
struct Hooks {
    before_part: Mutex<Option<Request>>,
    before_session_update: Mutex<Option<Request>>,
    commits: AtomicUsize,
}

struct Hooked {
    inner: Arc<dyn Space>,
    kernel: Arc<OnceLock<Kernel>>,
    hooks: Arc<Hooks>,
}

struct HookedEndpoint {
    inner: Arc<dyn Endpoint>,
    kernel: Arc<OnceLock<Kernel>>,
    hooks: Arc<Hooks>,
}

impl Space for Hooked {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let (kernel, hooks) = (Arc::clone(&self.kernel), Arc::clone(&self.hooks));
        self.inner
            .resolve(request, scope)
            .map_endpoint(move |inner| {
                Arc::new(HookedEndpoint {
                    inner,
                    kernel,
                    hooks,
                }) as Arc<dyn Endpoint>
            })
    }
}

#[async_trait]
impl Endpoint for HookedEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let target = inv.request.target.as_str();
        if target == "urn:iki:store:graph-select" {
            let query = inv.inline_str("query").unwrap_or_default();
            if query.contains("STR(?s) >") {
                let step = self.hooks.before_part.lock().unwrap().take();
                if let Some(request) = step {
                    let kernel = self.kernel.get().expect("the kernel is set");
                    kernel.issue(request, &Capability::root()).await?;
                }
            }
        } else if target == "urn:iki:store:graph-update"
            && inv.inline_str("graph").unwrap_or_default() == SESSIONS
        {
            let step = self.hooks.before_session_update.lock().unwrap().take();
            if let Some(request) = step {
                let kernel = self.kernel.get().expect("the kernel is set");
                kernel.issue(request, &Capability::root()).await?;
            }
        } else if target == "urn:iki:store:graph-update"
            && inv.inline_str("graph").unwrap_or_default() == LIVE
            && inv
                .inline_str("content")
                .unwrap_or_default()
                .contains("deleteDigest")
        {
            self.hooks.commits.fetch_add(1, Ordering::SeqCst);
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

fn hooked() -> (Arc<OnceLock<Kernel>>, Arc<Hooks>) {
    let cell = Arc::new(OnceLock::new());
    let hooks = Arc::new(Hooks::default());
    let store = Arc::new(ikigai_store::space(roomy_store())) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(Hooked {
            inner: store,
            kernel: Arc::clone(&cell),
            hooks: Arc::clone(&hooks),
        }) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default()));
    assert!(cell.set(kernel).is_ok());
    (cell, hooks)
}

/// ★ Deliverable 2: a comment written between two parts of the read. The rows read then mix
/// two versions of the item, so the commit's count and digest match nothing, and the delete
/// reads again: the new comment is archived with the rest, and nothing is left live or lost.
#[test]
fn a_comment_written_between_two_parts_is_archived_not_lost() {
    let (cell, hooks) = hooked();
    let kernel = cell.get().unwrap();
    let (number, iri) = item_past_the_answer(kernel, "Twenty long comments");
    *hooks.before_part.lock().unwrap() = Some(
        Request::new(
            Verb::Sink,
            Iri::parse("urn:iki:ledger:comment").expect("an IRI"),
        )
        .with_arg("item", ArgRef::Inline(number.as_bytes().to_vec()))
        .with_arg(
            "content",
            ArgRef::Inline(b"written between two parts".to_vec()),
        ),
    );
    let answer = try_as(
        kernel,
        &published_grants(),
        Verb::Delete,
        &format!("urn:iki:ledger:item:{}", &number[1..]),
        &[],
    )
    .unwrap_or_else(|e| panic!("delete with a write between two parts: {e}"));
    assert!(
        hooks.before_part.lock().unwrap().is_none(),
        "the comment was written between two parts"
    );
    assert!(
        hooks.commits.load(Ordering::SeqCst) >= 2,
        "the first commit matched nothing and the delete read again"
    );
    let archived = quads_in(kernel, GRAVEYARD, &iri);
    assert!(
        answer.contains(&format!("{archived} quad(s) moved")),
        "{answer}: {archived} archived"
    );
    assert_eq!(
        quads_in(kernel, LIVE, &iri),
        0,
        "nothing of it is left live"
    );
    let found = select(
        kernel,
        &format!(
            "ASK {{ GRAPH <{GRAVEYARD}> {{ ?c <https://ikigai-rs.dev/ns/ledger#onItem> <{iri}> ; \
             ?p \"written between two parts\" }} }}"
        ),
    );
    assert!(
        found.contains("true"),
        "the new comment is archived: {found}"
    );
}

/// One subject whose quads alone pass the store's answer: no part can hold it, so the delete
/// is refused in one sentence naming that subject, and the item stays whole. This crate writes
/// no such subject (each write is under 1 MiB); it is written here through the store's door.
#[test]
fn one_subject_past_the_answer_is_refused_by_name_and_the_item_stays_whole() {
    let kernel = kernel_over(roomy_store());
    let iri = append_iri(&kernel, "An item with one huge comment", &[]);
    let comment = "urn:iki:ledger:default:comment:huge";
    for k in 0..20 {
        let text = format!("part {k} {}", "z".repeat(900_000));
        sink(
            &kernel,
            "urn:iki:store:graph-update",
            &[
                ("graph", LIVE),
                (
                    "content",
                    &format!(
                        "INSERT DATA {{ GRAPH <{LIVE}> {{ <{comment}> \
                         <https://ikigai-rs.dev/ns/ledger#onItem> <{iri}> ; \
                         <https://ikigai-rs.dev/ns/ledger#note{k}> \"{text}\" }} }}"
                    ),
                ),
            ],
        );
    }
    let before = quads_in(&kernel, LIVE, &iri);
    let refused = try_as(
        &kernel,
        &published_grants(),
        Verb::Delete,
        "urn:iki:ledger:item:1",
        &[],
    )
    .expect_err("one subject past the answer is refused");
    assert_eq!(
        refused.to_string(),
        format!(
            "invalid argument `item`: `{comment}` is too large to read here: its quads alone are \
             larger than this store answers (16 MiB by default), so it was read in no part and \
             the item was not removed: it is whole in the ledger"
        )
    );
    assert_eq!(quads_in(&kernel, LIVE, &iri), before, "the item is whole");
}

/// A purge removes the session summaries of its own item only: one recorded on another item
/// between the read of the names and their removal is that item's by then, and stays whole.
#[test]
fn a_summary_recorded_on_another_item_during_a_purge_stays() {
    let (cell, hooks) = hooked();
    let kernel = cell.get().unwrap();
    let one = append_iri(kernel, "The item to purge", &[]);
    let two = append_iri(kernel, "Another item", &[]);
    let update = |text: &str| {
        Request::new(
            Verb::Sink,
            Iri::parse("urn:iki:store:graph-update").expect("an IRI"),
        )
        .with_arg("graph", ArgRef::Inline(SESSIONS.as_bytes().to_vec()))
        .with_arg("content", ArgRef::Inline(text.as_bytes().to_vec()))
    };
    let ns = "https://ikigai-rs.dev/ns/ledger#";
    let held = |name: &str, item: &str| {
        format!(
            "<urn:iki:ledger:default:session:{name}> <{ns}sessionItem> <{item}> ; <{ns}turns> 1 ."
        )
    };
    block_on(kernel.issue(
        update(&format!(
            "INSERT DATA {{ GRAPH <{SESSIONS}> {{ {} {} }} }}",
            held("moves", &one),
            held("stays", &one)
        )),
        &Capability::root(),
    ))
    .expect("two summaries of the first item");
    let moved = "<urn:iki:ledger:default:session:moves>";
    *hooks.before_session_update.lock().unwrap() = Some(update(&format!(
        "DELETE {{ GRAPH <{SESSIONS}> {{ {moved} <{ns}sessionItem> <{one}> }} }} \
         INSERT {{ GRAPH <{SESSIONS}> {{ {moved} <{ns}sessionItem> <{two}> }} }} WHERE {{ }}"
    )));
    try_as(
        kernel,
        &published_grants(),
        Verb::Delete,
        "urn:iki:ledger:purge",
        &[("content", "#1")],
    )
    .unwrap_or_else(|e| panic!("purge of the first item: {e}"));
    assert!(
        hooks.before_session_update.lock().unwrap().is_none(),
        "the summary moved before the removal"
    );
    let left = select(
        kernel,
        &format!("SELECT ?s ?p ?o WHERE {{ GRAPH <{SESSIONS}> {{ ?s ?p ?o }} }}"),
    );
    let left: serde_json::Value = serde_json::from_str(&left).expect("JSON");
    let left = left["results"]["bindings"].as_array().expect("rows");
    assert_eq!(left.len(), 2, "the other item's summary is whole: {left:?}");
    assert!(
        left.iter()
            .all(|row| row["s"]["value"] == "urn:iki:ledger:default:session:moves"),
        "the purged item's own summary is gone: {left:?}"
    );
}
