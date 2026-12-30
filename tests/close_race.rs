//! **A close decides inside its update, so a race cannot duplicate it or lose a claim**
//! (ledger #2764).
//!
//! `close` reads its item and then writes. Until this suite it decided from that read: the
//! item was open, so the write appended a `closed` status event and set `closedAt`; the item
//! was claimed, so it wrote "Closed while claimed by …". The update re-checked only that the
//! item was still live. So N concurrent closes of one claimed item each released the claim,
//! each wrote the release comment and each recorded a close; and a claim that committed
//! between a close's read and its update was retracted with no record at all.
//!
//! Both schedules are forced, not hoped for: the store is wrapped so that a close's update
//! to the live graph waits until every close has read (the concurrent case), or so that a
//! whole claim runs and commits just before it (the late claim).
//!
//! `reopen` had the same shape with no condition at all (ledger #2766): it required its item
//! and wrote, so reopening an open item appended an `open` status event, and concurrent
//! reopens of one closed item each appended one. The same schedules force those too.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Poll;

use async_trait::async_trait;
use common::*;
use futures::executor::block_on;
use ikigai_core::{
    ArgRef, Capability, Endpoint, Fallback, Invocation, Iri, Kernel, Representation, Request,
    Resolution, Result, Scope, Space, Verb,
};
use ikigai_store::DurableStore;

const LIVE: &str = "urn:iki:ledger:graph:default";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

/// How the next live-graph updates are held back.
#[derive(Default)]
struct Schedule {
    /// A request to run first, once, when the next live-graph update arrives.
    armed: Mutex<Option<Request>>,
    /// The first writer's receipt and optional reads before the second writer resumes.
    receipt: Mutex<Option<Vec<u8>>>,
    inspect: Mutex<Vec<Request>>,
    observed: Mutex<Vec<Vec<u8>>>,
    /// How many live-graph updates still to hold at the gate.
    gated: Mutex<usize>,
    /// How many have arrived at it.
    arrived: AtomicUsize,
    /// How many it holds until all have arrived.
    width: AtomicUsize,
}

struct Interleave {
    inner: Arc<dyn Space>,
    kernel: Arc<OnceLock<Kernel>>,
    schedule: Arc<Schedule>,
}

struct BeforeLiveUpdate {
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
                Arc::new(BeforeLiveUpdate {
                    inner,
                    kernel,
                    schedule,
                }) as Arc<dyn Endpoint>
            })
    }
}

#[async_trait]
impl Endpoint for BeforeLiveUpdate {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let to_live = inv.request.target.as_str() == "urn:iki:store:graph-update"
            && inv.inline_str("graph").map(|g| g == LIVE).unwrap_or(false);
        if to_live {
            let first = self.schedule.armed.lock().unwrap().take();
            if let Some(first) = first {
                let kernel = self.kernel.get().expect("the kernel is set");
                let answer = kernel.issue(first, &Capability::root()).await?;
                *self.schedule.receipt.lock().unwrap() = Some(answer.bytes.to_vec());
                let reads = std::mem::take(&mut *self.schedule.inspect.lock().unwrap());
                for read in reads {
                    let face = kernel.issue(read, &Capability::root()).await?;
                    self.schedule
                        .observed
                        .lock()
                        .unwrap()
                        .push(face.bytes.to_vec());
                }
            }
            let held = {
                let mut gated = self.schedule.gated.lock().unwrap();
                let held = *gated > 0;
                *gated = gated.saturating_sub(1);
                held
            };
            if held {
                self.schedule.arrived.fetch_add(1, Ordering::SeqCst);
                let width = self.schedule.width.load(Ordering::SeqCst);
                futures::future::poll_fn(|cx| {
                    if self.schedule.arrived.load(Ordering::SeqCst) >= width {
                        Poll::Ready(())
                    } else {
                        cx.waker().wake_by_ref();
                        Poll::Pending
                    }
                })
                .await;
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

/// Every value of `?v` the query binds, in order.
fn values(kernel: &Kernel, query: &str) -> Vec<String> {
    let json: serde_json::Value =
        serde_json::from_str(&select(kernel, query)).expect("the store answers JSON");
    json["results"]["bindings"]
        .as_array()
        .expect("bindings")
        .iter()
        .map(|row| row["v"]["value"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Every comment body on `item`.
fn comments(kernel: &Kernel, item: &str) -> Vec<String> {
    values(
        kernel,
        &format!(
            "SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ ?c <{NS}onItem> <{item}> ; \
             <{NS}body> ?v ; a <{NS}Comment> }} }}"
        ),
    )
}

/// The release comments on `item`.
fn releases(kernel: &Kernel, item: &str) -> Vec<String> {
    comments(kernel, item)
        .into_iter()
        .filter(|body| body.starts_with("Closed while claimed by "))
        .collect()
}

/// The `closed` status events of `item`.
fn close_events(kernel: &Kernel, item: &str) -> Vec<String> {
    values(
        kernel,
        &format!(
            "SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ ?v a <{NS}StatusEvent> ; \
             <{NS}onItem> <{item}> ; <{NS}status> <{NS}closed> }} }}"
        ),
    )
}

/// Every `closedAt` of `item`.
fn closed_at(kernel: &Kernel, item: &str) -> Vec<String> {
    values(
        kernel,
        &format!("SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}closedAt> ?v }} }}"),
    )
}

/// Every claim holder on `item`.
fn holders(kernel: &Kernel, item: &str) -> Vec<String> {
    values(
        kernel,
        &format!("SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}claimedBy> ?v }} }}"),
    )
}

/// ★ Evidence on closes that race (ledger #2842): one close is recorded, and each loser's evidence
/// joins that close rather than going nowhere, because the update decides where it lands.
#[test]
fn racing_closes_record_one_event_with_all_their_evidence() {
    const CLOSES: usize = 4;
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "probe", &[]);
    schedule.width.store(CLOSES, Ordering::SeqCst);
    *schedule.gated.lock().unwrap() = CLOSES;
    let proofs: Vec<String> = (0..CLOSES).map(|k| format!("urn:test:proof:{k}")).collect();
    let root = Capability::root();
    let answers = block_on(futures::future::join_all(proofs.iter().map(|proof| {
        kernel.issue(
            request(
                Verb::Sink,
                "urn:iki:ledger:close",
                &[("item", "#1"), ("evidence", proof)],
            ),
            &root,
        )
    })));
    assert_eq!(schedule.arrived.load(Ordering::SeqCst), CLOSES);
    assert!(answers.iter().all(|a| a.is_ok()), "{answers:?}");
    assert_eq!(close_events(kernel, &item).len(), 1, "one close event");
    assert_eq!(
        values(
            kernel,
            &format!(
                "SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ ?e a <{NS}StatusEvent> ; <{NS}onItem> <{item}> ; \
                 <{NS}evidence> ?v }} }} ORDER BY ?v"
            ),
        ),
        proofs,
        "no close lost what it was given"
    );
}

/// ★ The reporter's shape: claim, then four closes at once, every one of them reading the
/// item open and claimed before any writes. Exactly one close releases the claim and records
/// it, and exactly one close is recorded; the other three are verdict edits and say so. On
/// 0.14.0 all four wrote the release comment, a `closed` event and a `closedAt`.
#[test]
fn concurrent_closes_of_a_claimed_item_release_and_record_once() {
    const CLOSES: usize = 4;
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "probe", &[]);
    sink(
        kernel,
        "urn:iki:ledger:claim",
        &[("item", "#1"), ("content", "h1")],
    );
    schedule.width.store(CLOSES, Ordering::SeqCst);
    *schedule.gated.lock().unwrap() = CLOSES;
    let notes: Vec<String> = (1..=CLOSES).map(|k| format!("close {k}")).collect();
    let root = Capability::root();
    let answers = block_on(futures::future::join_all(notes.iter().map(|note| {
        kernel.issue(
            request(
                Verb::Sink,
                "urn:iki:ledger:close",
                &[("item", "#1"), ("reason", "done"), ("content", note)],
            ),
            &root,
        )
    })));
    assert_eq!(
        schedule.arrived.load(Ordering::SeqCst),
        CLOSES,
        "every close reached its update before any wrote"
    );
    let answers: Vec<String> = answers
        .into_iter()
        .map(|a| String::from_utf8_lossy(&a.expect("every close succeeds").bytes).into_owned())
        .collect();

    assert_eq!(
        releases(kernel, &item),
        ["Closed while claimed by h1; the claim is released."],
        "one release, recorded once; answers: {answers:?}"
    );
    assert_eq!(close_events(kernel, &item).len(), 1, "one close event");
    assert_eq!(closed_at(kernel, &item).len(), 1, "one closedAt");
    assert!(holders(kernel, &item).is_empty(), "the claim is released");
    let mut bodies = comments(kernel, &item);
    bodies.sort();
    let mut want: Vec<String> = notes.clone();
    want.push("Closed while claimed by h1; the claim is released.".to_string());
    want.sort();
    assert_eq!(bodies, want, "every note, and one release");

    let released: Vec<&String> = answers.iter().filter(|a| a.contains("released")).collect();
    assert_eq!(released, ["closed #1 (done), released h1\n"], "{answers:?}");
    let edits = answers
        .iter()
        .filter(|a| {
            a.as_str() == "closed #1 (done); it was already closed, so only the verdict changed\n"
        })
        .count();
    assert_eq!(edits, CLOSES - 1, "{answers:?}");
}

/// ★ A claim that commits between a close's read (the item open and free) and its update is
/// released by that update, and the release is recorded, naming the claim it released. On
/// 0.14.0 it was retracted with no comment, and the answer named nobody.
#[test]
fn a_claim_landing_between_a_closes_read_and_its_update_is_recorded() {
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "probe", &[]);
    *schedule.armed.lock().unwrap() = Some(request(
        Verb::Sink,
        "urn:iki:ledger:claim",
        &[("item", "#1"), ("content", "late-worker")],
    ));
    let answer = sink(kernel, "urn:iki:ledger:close", &[("item", "#1")]);
    assert!(
        schedule.armed.lock().unwrap().is_none(),
        "the claim never ran"
    );
    assert!(holders(kernel, &item).is_empty(), "the claim is released");
    assert_eq!(
        releases(kernel, &item),
        ["Closed while claimed by late-worker; the claim is released."]
    );
    assert_eq!(answer, "closed #1 (done), released late-worker\n");
    assert_eq!(close_events(kernel, &item).len(), 1);
}

/// The JSON face of the same race names the claim this update released.
#[test]
fn the_json_answer_names_the_claim_the_update_released() {
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    append_iri(kernel, "probe", &[]);
    *schedule.armed.lock().unwrap() = Some(request(
        Verb::Sink,
        "urn:iki:ledger:claim",
        &[("item", "#1"), ("content", "late-worker")],
    ));
    let answer = sink(
        kernel,
        "urn:iki:ledger:close",
        &[("item", "#1"), ("as", "application/json")],
    );
    let doc: serde_json::Value = serde_json::from_str(&answer).expect("JSON");
    assert_eq!(doc["outcome"], "closed", "{doc}");
    assert_eq!(doc["released"], "late-worker", "{doc}");
    assert!(doc.get("already_closed").is_none(), "{doc}");
}

/// Closing an already closed item stays allowed: it edits the verdict, keeps the close time,
/// writes no second event and no release, and says it was a verdict edit.
#[test]
fn closing_a_closed_item_edits_the_verdict_and_says_so() {
    let kernel = kernel();
    let item = append_iri(&kernel, "probe", &[]);
    assert_eq!(
        sink(&kernel, "urn:iki:ledger:close", &[("item", "#1")]),
        "closed #1 (done)\n"
    );
    let at = closed_at(&kernel, &item);
    assert_eq!(
        sink(
            &kernel,
            "urn:iki:ledger:close",
            &[("item", "#1"), ("reason", "wontfix")]
        ),
        "closed #1 (wontfix); it was already closed, so only the verdict changed\n"
    );
    assert_eq!(
        closed_at(&kernel, &item),
        at,
        "the close time does not move"
    );
    assert_eq!(close_events(&kernel, &item).len(), 1);
    let doc: serde_json::Value = serde_json::from_str(&sink(
        &kernel,
        "urn:iki:ledger:close",
        &[
            ("item", "#1"),
            ("reason", "done"),
            ("as", "application/json"),
        ],
    ))
    .expect("JSON");
    assert_eq!(doc["outcome"], "closed", "{doc}");
    assert_eq!(doc["reason"], "done", "{doc}");
    assert_eq!(doc["already_closed"], true, "{doc}");
    assert!(
        source(&kernel, "urn:iki:ledger:item:1", &[]).contains("(done)"),
        "the verdict is the latest"
    );
}

// --------------------------------------------------------------------- reopen (#2766)

/// The status of every status event of `item`, in the order the ledger sequenced them.
fn history(kernel: &Kernel, item: &str) -> Vec<String> {
    values(
        kernel,
        &format!(
            "SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ ?e a <{NS}StatusEvent> ; \
             <{NS}onItem> <{item}> ; <{NS}status> ?v ; <{NS}eventSequence> ?n }} }} ORDER BY ?n"
        ),
    )
    .into_iter()
    .map(|status| status.trim_start_matches(NS).to_string())
    .collect()
}

/// Every `awaitingAt` of `item`.
fn awaiting_at(kernel: &Kernel, item: &str) -> Vec<String> {
    values(
        kernel,
        &format!("SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}awaitingAt> ?v }} }}"),
    )
}

/// ★ Reopening an item that is already open changes nothing and says so (ledger #2766). On
/// 0.14.1 it appended an `open` status event to an item that was never closed, and reset
/// its hand-back decision time.
#[test]
fn reopening_an_open_item_changes_nothing_and_says_so() {
    let kernel = kernel();
    let item = append_iri(&kernel, "probe", &[]);
    let before = awaiting_at(&kernel, &item);
    let answer = sink(&kernel, "urn:iki:ledger:reopen", &[("item", "#1")]);
    assert_eq!(
        history(&kernel, &item),
        Vec::<String>::new(),
        "no status event"
    );
    assert_eq!(awaiting_at(&kernel, &item), before, "no hand-back decision");
    assert_eq!(
        answer,
        "#1 was already open, so the reopen changed nothing\n"
    );

    // And after a real close and reopen, a second reopen adds nothing either.
    sink(&kernel, "urn:iki:ledger:close", &[("item", "#1")]);
    assert_eq!(
        sink(&kernel, "urn:iki:ledger:reopen", &[("item", "#1")]),
        "reopened #1\n"
    );
    assert_eq!(
        sink(&kernel, "urn:iki:ledger:reopen", &[("item", "#1")]),
        "#1 was already open, so the reopen changed nothing\n"
    );
    assert_eq!(history(&kernel, &item), ["closed", "open"]);
    assert_eq!(
        sink(
            &kernel,
            "urn:iki:ledger:reopen",
            &[("item", "#1"), ("content", "still open")]
        ),
        "#1 was already open, so the reopen only added the note\n"
    );
    assert!(comments(&kernel, &item).contains(&"still open".to_string()));
    assert_eq!(history(&kernel, &item), ["closed", "open"]);
}

/// ★ Four reopens of one closed item, every one of them reading it before any writes:
/// exactly one records the reopen. On 0.14.1 each appended an `open` status event.
#[test]
fn concurrent_reopens_of_a_closed_item_record_one_reopen() {
    const REOPENS: usize = 4;
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "probe", &[]);
    sink(kernel, "urn:iki:ledger:close", &[("item", "#1")]);
    schedule.width.store(REOPENS, Ordering::SeqCst);
    *schedule.gated.lock().unwrap() = REOPENS;
    let root = Capability::root();
    let answers = block_on(futures::future::join_all((0..REOPENS).map(|_| {
        kernel.issue(
            request(Verb::Sink, "urn:iki:ledger:reopen", &[("item", "#1")]),
            &root,
        )
    })));
    assert_eq!(
        schedule.arrived.load(Ordering::SeqCst),
        REOPENS,
        "every reopen reached its update before any wrote"
    );
    let mut answers: Vec<String> = answers
        .into_iter()
        .map(|a| String::from_utf8_lossy(&a.expect("every reopen succeeds").bytes).into_owned())
        .collect();
    assert_eq!(history(kernel, &item), ["closed", "open"], "{answers:?}");
    answers.sort();
    let mut want = vec!["#1 was already open, so the reopen changed nothing\n"; REOPENS - 1];
    want.push("reopened #1\n");
    want.sort();
    assert_eq!(answers, want);
}

/// ★ A reopen landing between a close's read and its update: the item was open, so the
/// reopen changes nothing and the close records the one transition. On 0.14.1 the history
/// was `open, closed`, an `open` event for an item that had never been closed.
#[test]
fn a_reopen_landing_inside_a_close_leaves_one_order() {
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "probe", &[]);
    *schedule.armed.lock().unwrap() = Some(request(
        Verb::Sink,
        "urn:iki:ledger:reopen",
        &[("item", "#1")],
    ));
    assert_eq!(
        sink(kernel, "urn:iki:ledger:close", &[("item", "#1")]),
        "closed #1 (done)\n"
    );
    assert!(
        schedule.armed.lock().unwrap().is_none(),
        "the reopen never ran"
    );
    assert_eq!(history(kernel, &item), ["closed"]);
    assert_eq!(closed_at(kernel, &item).len(), 1);
}

/// And the other way round: a close landing between a reopen's read and its update edits the
/// verdict of the closed item, and the reopen then records the one reopen.
#[test]
fn a_close_landing_inside_a_reopen_leaves_one_order() {
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "probe", &[]);
    sink(kernel, "urn:iki:ledger:close", &[("item", "#1")]);
    *schedule.armed.lock().unwrap() = Some(request(
        Verb::Sink,
        "urn:iki:ledger:close",
        &[("item", "#1"), ("reason", "wontfix")],
    ));
    assert_eq!(
        sink(kernel, "urn:iki:ledger:reopen", &[("item", "#1")]),
        "reopened #1\n"
    );
    assert!(
        schedule.armed.lock().unwrap().is_none(),
        "the close never ran"
    );
    assert_eq!(history(kernel, &item), ["closed", "open"]);
    assert!(closed_at(kernel, &item).is_empty(), "the reopen removed it");
}

/// Each status event of `item` that counts toward its sequence: `sequence status`, in order.
fn sequenced(kernel: &Kernel, item: &str) -> Vec<String> {
    values(
        kernel,
        &format!(
            "SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ ?e a <{NS}StatusEvent> ; \
             <{NS}onItem> <{item}> ; <{NS}status> ?s ; <{NS}eventSequence> ?n }} \
             BIND(CONCAT(STR(?n), \" \", STRAFTER(STR(?s), \"#\")) AS ?v) }} ORDER BY ?n"
        ),
    )
}

/// ★ A reopen landing between a close's read of the item's status events and its update
/// (ledger #3256). The close lists the events it read, so the reopen's is not on its list: the
/// close's update finds one more status event than it read and writes nothing, and the close is
/// made again from a fresh read. Without that guard the close counted the events it had read
/// and repeated the reopen's sequence, and its evidence missed the close that stands.
#[test]
fn a_reopen_landing_inside_a_close_of_a_closed_item_numbers_each_event_once() {
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "probe", &[]);
    sink(kernel, "urn:iki:ledger:close", &[("item", "#1")]);
    *schedule.armed.lock().unwrap() = Some(request(
        Verb::Sink,
        "urn:iki:ledger:reopen",
        &[("item", "#1")],
    ));
    assert_eq!(
        sink(
            kernel,
            "urn:iki:ledger:close",
            &[
                ("item", "#1"),
                ("reason", "wontfix"),
                ("evidence", "urn:test:proof:late")
            ],
        ),
        "closed #1 wontfix (1 evidence)\n"
    );
    assert!(
        schedule.armed.lock().unwrap().is_none(),
        "the reopen never ran"
    );
    assert_eq!(sequenced(kernel, &item), ["1 closed", "2 open", "3 closed"]);
    assert_eq!(
        values(
            kernel,
            &format!(
                "SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ ?e <{NS}onItem> <{item}> ; \
                 <{NS}eventSequence> 3 ; <{NS}evidence> ?v }} }}"
            ),
        ),
        ["urn:test:proof:late"],
        "the evidence is on the close that stands"
    );
}

/// And a close landing between a reopen's read and its update: the reopen is made again, and
/// numbers its event after the close's.
#[test]
fn a_close_landing_inside_a_reopen_of_a_reopened_item_numbers_each_event_once() {
    let (cell, schedule) = scheduled();
    let kernel = cell.get().unwrap();
    let item = append_iri(kernel, "probe", &[]);
    sink(kernel, "urn:iki:ledger:close", &[("item", "#1")]);
    sink(kernel, "urn:iki:ledger:reopen", &[("item", "#1")]);
    *schedule.armed.lock().unwrap() = Some(request(
        Verb::Sink,
        "urn:iki:ledger:close",
        &[("item", "#1")],
    ));
    assert_eq!(
        sink(kernel, "urn:iki:ledger:reopen", &[("item", "#1")]),
        "reopened #1\n"
    );
    assert!(
        schedule.armed.lock().unwrap().is_none(),
        "the close never ran"
    );
    assert_eq!(
        sequenced(kernel, &item),
        ["1 closed", "2 open", "3 closed", "4 open"]
    );
}

#[path = "close_race/guarded.rs"]
mod guarded;

#[path = "close_race/claim_digest.rs"]
mod claim_digest;
