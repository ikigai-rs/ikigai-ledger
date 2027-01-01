//! **An item whose text passes 1 MiB is deleted, archived whole** (ledger #5513).
//!
//! The store refuses any SPARQL text over 1 MiB (`MAX_SPARQL_BYTES`) before parsing it. Through
//! 0.28.6 a recoverable delete spelled every quad it moved into one `INSERT DATA` for the
//! graveyard, and named every quad twice more in its commit (the `DELETE` and the race check of
//! ledger #2780), so an item with five comments of 900 KB could not be deleted at all: the
//! store answered `InvalidArgument { name: "content", … 4505868 bytes … }`. Now the archive is
//! written in batches under the bound, and the commit spells no row: it compares a count and a
//! digest the store computes over what the selector matches now with the ones computed from the
//! rows read.
//!
//! Each test here failed on 0.28.6 with that refusal (or, for the 10,000 comments, the same
//! refusal past the bound on the commit), because of the defect.

mod common;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use async_trait::async_trait;
use common::*;
use ikigai_core::{
    ArgRef, Capability, Endpoint, Error, Fallback, Invocation, Iri, Kernel, Representation,
    Request, Resolution, Result, Scope, Space, Verb,
};
use ikigai_store::DurableStore;

const LIVE: &str = "urn:iki:ledger:graph:default";
const GRAVEYARD: &str = "urn:iki:ledger:graph:default:deleted";
const SESSIONS: &str = "urn:iki:ledger:graph:default:session";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const SECRET: &str = "token ghp_0123456789abcdef pasted by mistake";

/// What the hook does to a store write.
#[derive(Clone)]
enum Act {
    /// Refuse it, as a crash or a refusal at that point would leave things.
    Stop,
    /// Run this request first, then the write.
    Before(Request),
}

/// The hook's plan: what to do at the n-th write to the graveyard (1-based), and at the
/// delete's commit in the live graph. Each fires once. And how many writes to the session graph
/// pass before every later one is refused.
#[derive(Default)]
struct Plan {
    at_graveyard_write: Option<(usize, Act)>,
    session_writes_left: Option<usize>,
    at_commit: Option<Act>,
}

#[derive(Default)]
struct Hooks {
    plan: Mutex<Plan>,
    graveyard_writes: AtomicUsize,
    /// Set while the hook runs a request of its own, whose writes pass untouched.
    inside: AtomicBool,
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
        let update = inv.request.target.as_str() == "urn:iki:store:graph-update";
        if update && !self.hooks.inside.load(Ordering::SeqCst) {
            let graph = inv.inline_str("graph").unwrap_or_default();
            let act = if graph == GRAVEYARD {
                let n = self.hooks.graveyard_writes.fetch_add(1, Ordering::SeqCst) + 1;
                let mut plan = self.hooks.plan.lock().unwrap();
                match &plan.at_graveyard_write {
                    Some((at, _)) if *at == n => plan.at_graveyard_write.take().map(|(_, a)| a),
                    _ => None,
                }
            } else if graph == SESSIONS {
                match &mut self.hooks.plan.lock().unwrap().session_writes_left {
                    Some(0) => Some(Act::Stop),
                    Some(left) => {
                        *left -= 1;
                        None
                    }
                    None => None,
                }
            } else if graph == LIVE
                && inv
                    .inline_str("content")
                    .map(|c| c.contains("deleteDigest"))
                    .unwrap_or(false)
            {
                self.hooks.plan.lock().unwrap().at_commit.take()
            } else {
                None
            };
            match act {
                Some(Act::Stop) => {
                    return Err(Error::Unavailable("stopped by the test".to_string()));
                }
                Some(Act::Before(request)) => {
                    let kernel = self.kernel.get().expect("the kernel is set");
                    self.hooks.inside.store(true, Ordering::SeqCst);
                    let ran = kernel.issue(request, &Capability::root()).await;
                    self.hooks.inside.store(false, Ordering::SeqCst);
                    ran.expect("the request the test runs in the window");
                }
                None => {}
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

/// A kernel whose store writes pass through [`Hooks`].
fn hooked() -> (Arc<OnceLock<Kernel>>, Arc<Hooks>) {
    let cell = Arc::new(OnceLock::new());
    let hooks = Arc::new(Hooks::default());
    let store = Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>;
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

fn request(verb: Verb, iri: &str, args: &[(&str, &str)]) -> Request {
    args.iter().fold(
        Request::new(verb, Iri::parse(iri).expect("a test IRI")),
        |r, (name, value)| r.with_arg(*name, ArgRef::Inline(value.as_bytes().to_vec())),
    )
}

/// One quad as text: each term as the results format gives it, kind, datatype and tag
/// included, so two quads that differ only in a datatype or a tag differ here too.
fn quad_text(row: &serde_json::Value) -> String {
    ["s", "p", "o"]
        .iter()
        .map(|v| row[v].to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every quad of `item` in `graph`: its own, its comments', and the edges pointing at it, but a
/// tombstone's and those that stay by design: another item's history (`editTarget`,
/// `evidence`) and the transition feed's entries (`transitionItem`, `transitionEvent`,
/// immutable since ledger #4116).
fn quads_of(kernel: &Kernel, graph: &str, item: &str) -> HashSet<String> {
    let json: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &format!(
            "SELECT ?s ?p ?o WHERE {{ GRAPH <{graph}> {{ ?s ?p ?o . \
             FILTER((?s = <{item}> || ?o = <{item}> || EXISTS {{ ?s <{NS}onItem> <{item}> }}) \
             && ?p NOT IN (<{NS}deletedItem>, <{NS}editTarget>, <{NS}evidence>, \
             <{NS}transitionItem>, <{NS}transitionEvent>)) }} }}"
        ),
    ))
    .expect("the store answers JSON");
    json["results"]["bindings"]
        .as_array()
        .expect("results.bindings")
        .iter()
        .map(quad_text)
        .collect()
}

/// Whether any graph holds `text` as the start of a literal.
fn graphs_holding(kernel: &Kernel, text: &str) -> String {
    select(
        kernel,
        &format!(
            "SELECT DISTINCT ?g WHERE {{ GRAPH ?g {{ ?s ?p ?o FILTER(isLITERAL(?o) && \
             STRSTARTS(STR(?o), \"{text}\")) }} }}"
        ),
    )
}

fn write_store(kernel: &Kernel, graph: &str, data: &str) {
    sink(
        kernel,
        "urn:iki:store:graph-update",
        &[
            ("graph", graph),
            (
                "content",
                &format!("INSERT DATA {{ GRAPH <{graph}> {{ {data} }} }}"),
            ),
        ],
    );
}

/// Item #1 with five comments of 900 KB, through the comment door, the first one holding the
/// secret; and #2, which blocks it. Answers the item's IRI.
fn item_past_the_limit(kernel: &Kernel) -> String {
    let item = append_iri(kernel, "Five long comments", &[]);
    append(kernel, "A survivor that blocks it", &[]);
    sink(
        kernel,
        "urn:iki:ledger:link",
        &[("item", "#2"), ("content", "#1"), ("type", "blocks")],
    );
    for k in 0..5 {
        let text = if k == 0 {
            format!("{SECRET} {}", "s".repeat(900_000))
        } else {
            format!("comment {k} {}", "x".repeat(900_000))
        };
        sink(
            kernel,
            "urn:iki:ledger:comment",
            &[("item", "#1"), ("content", &text)],
        );
    }
    item
}

/// The item is live, whole and readable.
fn whole(kernel: &Kernel, item: &str, before: &HashSet<String>) {
    assert_eq!(&quads_of(kernel, LIVE, item), before, "the item is whole");
    let face = source(kernel, "urn:iki:ledger:item:1", &[]);
    assert!(face.contains("Five long comments"), "{}", &face[..200]);
}

/// The item is deleted: every quad it had is in the graveyard, and none in the live graph.
fn deleted(kernel: &Kernel, item: &str, before: &HashSet<String>) {
    let archived = quads_of(kernel, GRAVEYARD, item);
    let missing: Vec<_> = before.difference(&archived).collect();
    assert!(
        missing.is_empty(),
        "{} quad(s) not archived, of {}",
        missing.len(),
        before.len()
    );
    let left = quads_of(kernel, LIVE, item);
    assert!(left.is_empty(), "{} quad(s) left live", left.len());
    assert!(try_verb(kernel, Verb::Source, "urn:iki:ledger:item:1", &[]).is_err());
    assert!(source(kernel, "urn:iki:ledger:item:2", &[]).contains("A survivor"));
}

/// ★ The reproduction: five comments of 900 KB. On 0.28.6 the delete was refused at 4,505,868
/// bytes and the item stayed.
#[test]
fn an_item_with_five_comments_of_900_kb_is_deleted_whole() {
    let kernel = kernel();
    let item = item_past_the_limit(&kernel);
    let before = quads_of(&kernel, LIVE, &item);
    assert!(before.len() > 10, "{}", before.len());

    let started = Instant::now();
    let answer = try_verb(&kernel, Verb::Delete, "urn:iki:ledger:item:1", &[])
        .unwrap_or_else(|e| panic!("delete of an item past 1 MiB: {e}"));
    eprintln!("deleted in {:?}: {answer}", started.elapsed());
    assert!(answer.contains("deleted"), "{answer}");
    deleted(&kernel, &item, &before);
    // The tombstone counts what moved.
    let count = select(
        &kernel,
        &format!(
            "SELECT ?n WHERE {{ GRAPH <{LIVE}> {{ ?t <{NS}deletedItem> <{item}> ; <{NS}quadCount> ?n }} }}"
        ),
    );
    assert!(count.contains(&format!("\"{}\"", before.len())), "{count}");
    // And a purge then destroys all of it.
    try_verb(
        &kernel,
        Verb::Delete,
        "urn:iki:ledger:purge",
        &[("content", "1")],
    )
    .expect("purge");
    assert!(quads_of(&kernel, GRAVEYARD, &item).is_empty());
    assert_eq!(
        graphs_holding(&kernel, SECRET).matches("urn:iki").count(),
        0
    );
}

/// Ten thousand short comments: what must fit is the count of rows, not only the size of
/// the text. Written straight into the store, as an importer would, in the comment door's shape.
#[test]
fn an_item_with_ten_thousand_short_comments_is_deleted_whole() {
    const COMMENTS: usize = 10_000;
    let kernel = kernel();
    let item = append_iri(&kernel, "Five long comments", &[]);
    append(&kernel, "A survivor that blocks it", &[]);
    sink(
        &kernel,
        "urn:iki:ledger:comment",
        &[("item", "#1"), ("content", "one through the door")],
    );
    let mut first = 0;
    while first < COMMENTS {
        let last = (first + 1_000).min(COMMENTS);
        let mut data = String::new();
        for k in first..last {
            data.push_str(&format!(
                "<urn:iki:ledger:default:comment:01JZ8Q3V7M2K9X4T6R5B{k:06}> a <{NS}Comment> ; \
                 <{NS}onItem> <{item}> ; <{NS}body> \"note {k}\" ; \
                 <http://purl.org/dc/terms/created> \"2020-02-01T00:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime> ; \
                 <{NS}itemRevision> {rev} .\n",
                rev = k + 10
            ));
        }
        write_store(&kernel, LIVE, &data);
        first = last;
    }
    let before = quads_of(&kernel, LIVE, &item);
    assert!(before.len() > 5 * COMMENTS, "{}", before.len());

    let started = Instant::now();
    let answer = try_verb(&kernel, Verb::Delete, "urn:iki:ledger:item:1", &[])
        .unwrap_or_else(|e| panic!("delete of an item with {COMMENTS} comments: {e}"));
    eprintln!(
        "{} quads deleted in {:?}: {answer}",
        before.len(),
        started.elapsed()
    );
    deleted(&kernel, &item, &before);
}

/// The number of graveyard writes a whole delete of [`item_past_the_limit`] makes.
fn graveyard_writes_of_a_delete() -> usize {
    let (cell, hooks) = hooked();
    let kernel = cell.get().unwrap();
    item_past_the_limit(kernel);
    let at_start = hooks.graveyard_writes.load(Ordering::SeqCst);
    try_verb(kernel, Verb::Delete, "urn:iki:ledger:item:1", &[]).expect("delete");
    hooks.graveyard_writes.load(Ordering::SeqCst) - at_start
}

/// ★ A stop after each archive batch, and just before the commit, leaves the item whole and
/// readable, and a second delete finishes the job.
#[test]
fn a_stop_after_any_archive_batch_or_before_the_commit_leaves_the_item_whole() {
    let batches = graveyard_writes_of_a_delete();
    assert!(batches >= 5, "4.5 MB in batches under 1 MiB: {batches}");
    // `stop` k stops the (k+1)-th graveyard write, after k batches; `batches` stops the commit.
    for stop in 0..=batches {
        let (cell, hooks) = hooked();
        let kernel = cell.get().unwrap();
        let item = item_past_the_limit(kernel);
        let before = quads_of(kernel, LIVE, &item);
        {
            let mut plan = hooks.plan.lock().unwrap();
            let at = hooks.graveyard_writes.load(Ordering::SeqCst);
            if stop < batches {
                plan.at_graveyard_write = Some((at + stop + 1, Act::Stop));
            } else {
                plan.at_commit = Some(Act::Stop);
            }
        }
        let refused = try_verb(kernel, Verb::Delete, "urn:iki:ledger:item:1", &[]);
        assert!(refused.is_err(), "stop {stop}: {refused:?}");
        whole(kernel, &item, &before);

        try_verb(kernel, Verb::Delete, "urn:iki:ledger:item:1", &[])
            .unwrap_or_else(|e| panic!("the second delete after stop {stop}: {e}"));
        deleted(kernel, &item, &before);
    }
}

/// ★ The race of ledger #2780 over an item past the limit: a comment written between the read
/// and the commit is never lost. The commit matches nothing, the delete reads again, and the
/// comment is archived with the rest.
#[test]
fn a_comment_written_before_the_commit_is_archived_not_lost() {
    let (cell, hooks) = hooked();
    let kernel = cell.get().unwrap();
    let item = item_past_the_limit(kernel);
    let racer = "a comment that raced the delete";
    hooks.plan.lock().unwrap().at_commit = Some(Act::Before(request(
        Verb::Sink,
        "urn:iki:ledger:comment",
        &[("item", "#1"), ("content", racer)],
    )));
    try_verb(kernel, Verb::Delete, "urn:iki:ledger:item:1", &[]).expect("delete");
    assert!(
        hooks.plan.lock().unwrap().at_commit.is_none(),
        "the comment ran in the window"
    );
    let held = graphs_holding(kernel, racer);
    assert!(held.contains(GRAVEYARD), "{held}");
    assert!(!held.contains(&format!("\"{LIVE}\"")), "{held}");
    let left = quads_of(kernel, LIVE, &item);
    assert!(left.is_empty(), "left live: {left:#?}");
    let archived = quads_of(kernel, GRAVEYARD, &item);
    assert!(
        archived.iter().any(|q| q.contains(racer)),
        "the racing comment is archived"
    );
}

/// ★ The digest alone stands between these writes and a loss: neither gives the item a new
/// dependent, which the commit checks apart. A link from another item adds one edge, and a title
/// changed out of band leaves even the count of quads as it was. Each lands just before the commit,
/// and what it wrote is archived.
#[test]
fn a_write_that_adds_no_dependent_before_the_commit_is_archived_not_lost() {
    let link = request(
        Verb::Sink,
        "urn:iki:ledger:link",
        &[("item", "#2"), ("content", "#1"), ("type", "related")],
    );
    let title = "http://purl.org/dc/terms/title";
    let retitle = |item: &str| {
        let update = format!(
            "DELETE {{ GRAPH <{LIVE}> {{ <{item}> <{title}> ?t }} }} \
             INSERT {{ GRAPH <{LIVE}> {{ <{item}> <{title}> \"raced\" }} }} \
             WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{title}> ?t }} }}"
        );
        request(
            Verb::Sink,
            "urn:iki:store:graph-update",
            &[("graph", LIVE), ("content", &update)],
        )
    };
    for linked in [true, false] {
        let (cell, hooks) = hooked();
        let kernel = cell.get().unwrap();
        let item = append_iri(kernel, "A raced item", &[]);
        append(kernel, "Another", &[]);
        let racer = if linked { link.clone() } else { retitle(&item) };
        hooks.plan.lock().unwrap().at_commit = Some(Act::Before(racer));
        try_verb(kernel, Verb::Delete, "urn:iki:ledger:item:1", &[]).expect("delete");
        let archived = quads_of(kernel, GRAVEYARD, &item);
        let wrote = if linked { "#related\"" } else { "\"raced\"" };
        assert!(
            archived.iter().any(|q| q.contains(wrote)),
            "linked {linked}: {archived:#?}"
        );
        assert!(quads_of(kernel, LIVE, &item).is_empty());
    }
}

/// ★ A purge that runs between two archive batches leaves nothing of the item in the graveyard
/// (ledger #2779's handshake, over batches: the delete checks for the purge's mark after its
/// LAST batch).
#[test]
fn a_purge_between_two_archive_batches_leaves_nothing_in_the_graveyard() {
    let (cell, hooks) = hooked();
    let kernel = cell.get().unwrap();
    let item = item_past_the_limit(kernel);
    let at = hooks.graveyard_writes.load(Ordering::SeqCst);
    hooks.plan.lock().unwrap().at_graveyard_write = Some((
        at + 2,
        Act::Before(request(
            Verb::Delete,
            "urn:iki:ledger:purge",
            &[("content", "1"), ("reason", "a pasted secret")],
        )),
    ));
    let answer = try_verb(kernel, Verb::Delete, "urn:iki:ledger:item:1", &[]);
    assert!(
        hooks.plan.lock().unwrap().at_graveyard_write.is_none(),
        "the purge ran between two batches"
    );
    let left = quads_of(kernel, GRAVEYARD, &item);
    assert!(
        left.is_empty(),
        "{} quad(s) of a purged item in the graveyard (delete answered {answer:?})",
        left.len()
    );
    assert_eq!(graphs_holding(kernel, SECRET).matches("urn:iki").count(), 0);
    let left = quads_of(kernel, LIVE, &item);
    assert!(left.is_empty(), "left live: {left:#?}");
}

/// How many quads `graph` holds, whatever they hang from: a quad of a comment whose `onItem` is
/// gone is one that [`quads_of`] cannot see.
fn size_of(kernel: &Kernel, graph: &str) -> usize {
    let json: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &format!("SELECT ?s ?p ?o WHERE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }}"),
    ))
    .expect("the store answers JSON");
    json["results"]["bindings"].as_array().unwrap().len()
}

/// ★ A delete that stopped after any archive batch, and then a purge of the item, still live:
/// nothing at all is left in the graveyard. A purge finds a comment there by its `onItem` alone,
/// so a batch that held a comment's text and not that edge left the text there for good.
#[test]
fn a_purge_after_a_stop_between_two_batches_leaves_nothing_in_the_graveyard() {
    // Sizes that move the end of the first batch through every quad of a comment.
    for size in (700..760).step_by(3) {
        let (cell, hooks) = hooked();
        let kernel = cell.get().unwrap();
        let item = append_iri(kernel, "Many comments", &[]);
        let mut data = String::new();
        for k in 0..900 {
            data.push_str(&format!(
                "<urn:iki:ledger:default:comment:01JZ8Q3V7M2K9X4T6R5B{k:06}> a <{NS}Comment> ; \
                 <{NS}onItem> <{item}> ; <{NS}body> \"{SECRET} {}\" ; <{NS}itemRevision> {k} .\n",
                "s".repeat(size)
            ));
        }
        write_store(kernel, LIVE, &data);
        write_store(
            kernel,
            LIVE,
            &data.replace("comment:01JZ8Q3V", "comment:01KZ8Q3V"),
        );
        let at = hooks.graveyard_writes.load(Ordering::SeqCst);
        hooks.plan.lock().unwrap().at_graveyard_write = Some((at + 2, Act::Stop));
        try_verb(kernel, Verb::Delete, "urn:iki:ledger:item:1", &[]).expect_err("stopped");
        assert!(size_of(kernel, GRAVEYARD) > 0, "one batch was archived");
        delete(kernel, "urn:iki:ledger:purge", &[("content", "1")]);
        assert_eq!(size_of(kernel, GRAVEYARD), 0, "comments of {size} bytes");
    }
}

/// ★ A purge that ran before a later batch took the edges the first one wrote, so every batch
/// carries its own: a delete that then stopped before taking its archive back leaves only quads
/// a second purge finds.
#[test]
fn a_stop_after_a_purge_between_two_batches_leaves_only_what_a_purge_finds() {
    let (cell, hooks) = hooked();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "One event over two batches", &[]);
    // `onItem` sorts between them: the first batch ends after it, and the reason goes in the
    // second.
    write_store(
        kernel,
        LIVE,
        &format!(
            "<urn:x:event> <{NS}onItem> <{item}> ; <{NS}body> \"{}\" .",
            "s".repeat(600_000)
        ),
    );
    write_store(
        kernel,
        LIVE,
        &format!(
            "<urn:x:event> <{NS}reason> \"{SECRET} {}\" .",
            "s".repeat(600_000)
        ),
    );
    let at = hooks.graveyard_writes.load(Ordering::SeqCst);
    hooks.plan.lock().unwrap().at_graveyard_write = Some((
        at + 2,
        Act::Before(request(
            Verb::Delete,
            "urn:iki:ledger:purge",
            &[("content", "1")],
        )),
    ));
    hooks.plan.lock().unwrap().at_commit = Some(Act::Stop);
    try_verb(kernel, Verb::Delete, "urn:iki:ledger:item:1", &[]).expect_err("stopped");
    assert!(size_of(kernel, GRAVEYARD) > 0, "the second batch landed");
    delete(kernel, "urn:iki:ledger:purge", &[("content", "1")]);
    assert_eq!(size_of(kernel, GRAVEYARD), 0);
}

/// ★ A purge that stopped while it removed an item's session summaries: a second purge finds
/// them. Since ledger #5527 a purge removes them by name, whole, up to 2,000 in one update and
/// without reading their text, so the stop is before that update; through 0.28.6 it removed
/// them as data, in batches, with each summary's edge to its item last.
#[test]
fn a_stop_while_summaries_are_removed_leaves_only_what_a_purge_finds() {
    let (cell, hooks) = hooked();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "An item with long sessions", &[]);
    for k in 0..3 {
        // A predicate that sorts after `sessionItem`, so a batch may end between the two.
        write_store(
            kernel,
            SESSIONS,
            &format!(
                "<urn:iki:ledger:default:session:long{k}> <{NS}sessionItem> <{item}> ; \
                 <{NS}workerName> \"{}\" .",
                "y".repeat(500_000)
            ),
        );
    }
    let whole = size_of(kernel, SESSIONS);
    hooks.plan.lock().unwrap().session_writes_left = Some(0);
    let purge = [("content", "1")];
    try_verb(kernel, Verb::Delete, "urn:iki:ledger:purge", &purge).expect_err("stopped");
    assert_eq!(
        size_of(kernel, SESSIONS),
        whole,
        "stopped before the summaries' removal"
    );
    hooks.plan.lock().unwrap().session_writes_left = None;
    delete(kernel, "urn:iki:ledger:purge", &purge);
    assert_eq!(size_of(kernel, SESSIONS), 0);
}

/// ★ No summary leaves the session graph before every one is in the graveyard: a delete stopped
/// between two batches of them leaves each quad in one graph or both.
#[test]
fn a_stop_while_summaries_are_archived_loses_none() {
    let (cell, hooks) = hooked();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "An item with long sessions", &[]);
    for k in 0..3 {
        write_store(
            kernel,
            SESSIONS,
            &format!(
                "<urn:iki:ledger:default:session:long{k}> <{NS}sessionItem> <{item}> ; \
                 <{NS}machineName> \"m{k} {}\" .",
                "y".repeat(500_000)
            ),
        );
    }
    let at = hooks.graveyard_writes.load(Ordering::SeqCst);
    // The item's own archive is one write, and its summaries are the next two.
    hooks.plan.lock().unwrap().at_graveyard_write = Some((at + 3, Act::Stop));
    try_verb(kernel, Verb::Delete, "urn:iki:ledger:item:1", &[]).expect_err("stopped");
    assert_eq!(size_of(kernel, SESSIONS), 6, "none removed yet");
}

/// ★ Session summaries over 1 MiB for one item move whole: into the graveyard, out of the
/// session graph.
#[test]
fn session_summaries_past_the_limit_move_whole() {
    let kernel = kernel();
    let item = append_iri(&kernel, "An item with long sessions", &[]);
    let mut summaries = HashSet::new();
    for k in 0..3 {
        let node = format!("urn:iki:ledger:default:session:long{k}");
        write_store(
            &kernel,
            SESSIONS,
            &format!(
                "<{node}> <{NS}sessionItem> <{item}> ; <{NS}machineName> \"m{k} {}\" .",
                "y".repeat(500_000)
            ),
        );
        summaries.insert(node);
    }
    let in_graph = |graph: &str| -> usize {
        let json: serde_json::Value = serde_json::from_str(&select(
            &kernel,
            &format!(
                "SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{graph}> {{ ?s <{NS}sessionItem> <{item}> . ?s ?p ?o }} }}"
            ),
        ))
        .unwrap();
        json["results"]["bindings"][0]["n"]["value"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    };
    assert_eq!(in_graph(SESSIONS), 6);
    try_verb(&kernel, Verb::Delete, "urn:iki:ledger:item:1", &[])
        .unwrap_or_else(|e| panic!("delete with 1.5 MB of session summaries: {e}"));
    assert_eq!(in_graph(SESSIONS), 0, "left in the session graph");
    assert_eq!(in_graph(GRAVEYARD), 6, "archived");
}

/// ★ The digest the commit compares is computed the same way here and in the store for every
/// kind of term: a literal with a language, a typed number, quotes, line breaks and non-ASCII
/// text. Written straight into the item, as an out-of-band editor may; a digest that differed
/// for any of them would refuse the delete after its retries.
#[test]
fn the_digest_matches_for_every_kind_of_literal() {
    let kernel = kernel();
    let item = append_iri(&kernel, "Odd literals", &[]);
    write_store(
        &kernel,
        LIVE,
        &format!(
            "<{item}> <urn:x:fr> \"titre\"@fr , \"Titel\"@de-CH ; \
             <urn:x:n> 42 , \"007\"^^<http://www.w3.org/2001/XMLSchema#integer> , 1.5 , 2.0e3 , true ; \
             <urn:x:q> \"say \\\"hi\\\" and 'bye'\" , \"line one\\nline two\\r\\n\\ttab\" ; \
             <urn:x:u> \"naïve café — 日本語 🎉\" , \"\" , \"a b\"^^<urn:x:custom> ; \
             <urn:x:same> \"one\" , \"one\"@en , <urn:x:one> ."
        ),
    );
    let before = quads_of(&kernel, LIVE, &item);
    try_verb(&kernel, Verb::Delete, "urn:iki:ledger:item:1", &[])
        .unwrap_or_else(|e| panic!("delete of an item with odd literals: {e}"));
    let archived = quads_of(&kernel, GRAVEYARD, &item);
    assert_eq!(
        before.difference(&archived).count(),
        0,
        "{before:#?} vs {archived:#?}"
    );
    assert!(quads_of(&kernel, LIVE, &item).is_empty());
}

/// What a recoverable delete and a purge of a live item cost, for an item with 5 comments, 100
/// and 1,000 (written through the comment door), median of fifteen of each, each in a fresh
/// ledger. 0.28.6 refuses the delete at 1,000 (about 1.9 MB of update text), and says so here.
/// Ignored; run it in release:
/// `cargo test --release --test delete_past_limit -- --ignored --nocapture measure`.
#[test]
#[ignore]
fn measure_delete_of_an_ordinary_item_and_a_long_one() {
    for (verb, iri, args) in [
        ("delete", "urn:iki:ledger:item:1", &[][..]),
        ("purge", "urn:iki:ledger:purge", &[("content", "#1")][..]),
    ] {
        // `MEASURE_COMMENTS=5,1000` measures those sizes only.
        let sizes: Vec<usize> = std::env::var("MEASURE_COMMENTS")
            .map(|list| {
                list.split(',')
                    .filter_map(|n| n.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_else(|_| vec![5, 100, 1_000]);
        for comments in sizes {
            let mut times = Vec::new();
            for _ in 0..15 {
                let kernel = kernel();
                append(&kernel, "An ordinary item", &[]);
                append(&kernel, "A survivor that blocks it", &[]);
                sink(
                    &kernel,
                    "urn:iki:ledger:link",
                    &[("item", "#2"), ("content", "#1"), ("type", "blocks")],
                );
                for k in 0..comments {
                    sink(
                        &kernel,
                        "urn:iki:ledger:comment",
                        &[
                            ("item", "#1"),
                            ("content", &format!("comment {k} on the item")),
                        ],
                    );
                }
                let started = Instant::now();
                if let Err(e) = try_verb(&kernel, Verb::Delete, iri, args) {
                    eprintln!(
                        "MEASURE {verb} {comments} comments: refused: {}",
                        &e.to_string()[..120]
                    );
                    break;
                }
                times.push(started.elapsed());
            }
            if times.len() < 15 {
                continue;
            }
            times.sort();
            eprintln!(
                "MEASURE {verb} {comments} comments: median {:?} (min {:?}, max {:?})",
                times[7], times[0], times[14]
            );
        }
    }
}
