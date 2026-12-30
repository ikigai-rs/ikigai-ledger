//! Ledger #5467: the list of ledgers (`urn:iki:ledger:ledgers`) is one kernel entry hung from
//! every ledger's graph thread, so a write to any one ledger drops all of it. Until 0.28.6 the
//! next read then ran the whole readiness read behind `next` again for every ledger. Each row's
//! readiness is now kept with the reads it came from, and a read of the list asks those reads
//! again: a ledger nobody wrote to answers them from the kernel's cache.
//!
//! These tests count the work, not the clock. Every read goes through `Kernel::issue_traced`,
//! and a sub-request that was not a cache hit is one that ran. Each is attributed to a ledger
//! by the graph threads it hangs from.

mod common;
use common::*;
use ikigai_core::{
    Capability, Clock, Fallback, Iri, Kernel, Request, Space, Time, TraceEvent, Tracer, Verb,
};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const NAMES: [&str; 5] = ["alpha", "beta", "gamma", "delta", "epsilon"];

#[derive(Default)]
struct Trace(Mutex<Vec<TraceEvent>>);
impl Tracer for Trace {
    fn wants_dependencies(&self) -> bool {
        true
    }

    fn record(&self, event: TraceEvent) {
        self.0.lock().unwrap().push(event);
    }
}

/// The list, read under `cap` in the face `face`, with every span the kernel recorded.
fn traced(kernel: &Kernel, cap: &Capability, face: &str) -> (String, Vec<TraceEvent>) {
    let trace = Arc::new(Trace::default());
    let request = Request::new(Verb::Source, Iri::parse("urn:iki:ledger:ledgers").unwrap())
        .with_arg("as", ikigai_core::ArgRef::Inline(face.as_bytes().to_vec()));
    let repr = futures::executor::block_on(kernel.issue_traced(request, cap, trace.clone()))
        .unwrap_or_else(|e| panic!("the list: {e}"));
    let events = std::mem::take(&mut *trace.0.lock().unwrap());
    (String::from_utf8(repr.bytes).unwrap(), events)
}

/// The ledgers whose graph threads a span hangs from.
fn ledgers_of(event: &TraceEvent) -> BTreeSet<&'static str> {
    NAMES
        .into_iter()
        .filter(|name| {
            let thread = ikigai_store::graph_thread(&format!("urn:iki:ledger:graph:{name}"));
            event
                .notes
                .iter()
                .any(|(key, value)| key == ikigai_core::DEPENDS_ON_NOTE && *value == thread)
        })
        .collect()
}

/// The sub-requests that ran rather than being served from the cache, by the ledgers they read.
fn ran(events: &[TraceEvent]) -> Vec<(String, BTreeSet<&'static str>)> {
    events
        .iter()
        .filter(|event| event.parent.is_some() && !event.cache_hit)
        .map(|event| (event.target.clone(), ledgers_of(event)))
        .collect()
}

fn reader(names: &[&str]) -> Capability {
    Capability::scoped(
        names
            .iter()
            .flat_map(|name| [format!("urn:cap:ledger:read:{name}"), graph_read(name)]),
    )
}

fn five_ledgers() -> Kernel {
    let kernel = kernel();
    for name in NAMES {
        for title in ["One", "Two", "Three"] {
            sink(
                &kernel,
                &format!("urn:iki:ledger:{name}:append"),
                &[("content", title)],
            );
        }
    }
    kernel
}

const FACES: [&str; 3] = ["text/plain", "application/json", "text/turtle"];

#[test]
fn a_write_to_one_of_five_ledgers_runs_only_that_ledgers_reads_again() {
    let kernel = five_ledgers();
    let cap = reader(&NAMES);
    let (before, cold) = traced(&kernel, &cap, "application/json");
    assert!(
        before.contains("\"name\":\"gamma\",\"graph\":\"urn:iki:ledger:graph:gamma\",\"open\":3,\"ready\":3,\"total\":3"),
        "{before}"
    );
    // Cold, every ledger runs: its totals and its readiness reads, and nothing reads two.
    for name in NAMES {
        assert!(
            ran(&cold).iter().any(|(_, read)| read.contains(name)),
            "{name} was not read cold"
        );
    }
    let (warm, events) = traced(&kernel, &cap, "application/json");
    assert_eq!(warm, before);
    assert_eq!(events.len(), 1, "a warm list is one cache hit");
    assert!(events[0].cache_hit);

    // A write that changes gamma's readiness: its second item is claimed.
    let claim = |kernel: &Kernel| {
        sink(
            kernel,
            "urn:iki:ledger:gamma:claim",
            &[("item", "2"), ("content", "worker-1"), ("lease", "30m")],
        )
    };
    claim(&kernel);
    let (after, events) = traced(&kernel, &cap, "application/json");
    assert!(
        after.contains("\"name\":\"gamma\",\"graph\":\"urn:iki:ledger:graph:gamma\",\"open\":3,\"ready\":2,\"total\":3"),
        "{after}"
    );
    let ran = ran(&events);
    assert!(!ran.is_empty(), "the list was not computed again");
    for (target, read) in &ran {
        assert_eq!(
            read,
            &BTreeSet::from(["gamma"]),
            "{target} ran for {read:?} after a write to gamma only"
        );
    }
    // No more than a cold row of gamma: its totals and its seven readiness reads.
    assert!(ran.len() <= 8, "{ran:?}");
    // Every other ledger was asked, and answered from the cache.
    for name in NAMES.into_iter().filter(|name| *name != "gamma") {
        let asked: Vec<_> = events
            .iter()
            .filter(|event| event.parent.is_some() && ledgers_of(event).contains(name))
            .collect();
        assert!(!asked.is_empty(), "{name}'s row was not checked");
        assert!(asked.iter().all(|event| event.cache_hit), "{name} ran");
    }

    // The same answer a list that kept nothing gives, on every face: the same writes in a new
    // kernel, read once.
    for face in FACES {
        let fresh = five_ledgers();
        claim(&fresh);
        assert_eq!(
            traced(&kernel, &cap, face).0,
            traced(&fresh, &cap, face).0,
            "{face}"
        );
    }
}

#[test]
fn an_unfiltered_next_after_the_write_answers_the_rows_readiness() {
    let kernel = five_ledgers();
    let cap = reader(&NAMES);
    traced(&kernel, &cap, "text/plain");
    sink(
        &kernel,
        "urn:iki:ledger:beta:claim",
        &[("item", "1"), ("content", "worker-1"), ("lease", "30m")],
    );
    // `next` with no query string, under the same capability, computes beta's ready set.
    let next = try_as(&kernel, &cap, Verb::Source, "urn:iki:ledger:beta:next", &[]).unwrap();
    assert!(next.contains("ready: 2"), "{next}");
    let (after, events) = traced(&kernel, &cap, "text/plain");
    assert!(
        after.contains("beta                          3 open      3 total      2 ready"),
        "{after}"
    );
    // Only beta's totals and close conditions ran: its readiness came from `next`.
    let ran = ran(&events);
    assert_eq!(ran.len(), 1, "{ran:?}");
    assert_eq!(ran[0].0, "urn:iki:store:graph-select");
    assert_eq!(ran[0].1, BTreeSet::from(["beta"]));
}

/// A clock the test moves by hand.
struct HandClock(Arc<AtomicU64>);
impl Clock for HandClock {
    fn now(&self) -> Time {
        Time::from_millis(self.0.load(Ordering::SeqCst))
    }
}

const T0: u64 = 1_789_430_400_000;
const B: &str = "urn:iki:gonk:client:bbbb";
const R: &str = "urn:iki:gonk:client:rrrr";

fn worker(ledger: &str, principal: &str) -> Capability {
    Capability::scoped([
        format!("urn:cap:ledger:read:{ledger}"),
        format!("urn:cap:ledger:claim:{ledger}"),
        graph_read(ledger),
        graph_write(ledger),
    ])
    .with_principal(principal)
    .unwrap()
}

/// The `ready` of `ledger`'s row in the JSON face.
fn ready(list: &str, ledger: &str) -> u64 {
    let list: serde_json::Value = serde_json::from_str(list).unwrap();
    list["ledgers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == ledger)
        .unwrap_or_else(|| panic!("no {ledger} in {list}"))["ready"]
        .as_u64()
        .unwrap()
}

#[test]
fn an_offer_that_runs_out_changes_ready_for_its_own_ledgers_row_only() {
    let now = Arc::new(AtomicU64::new(T0));
    let at = |seconds: u64| now.store(T0 + seconds * 1000, Ordering::SeqCst);
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(
            ikigai_store::DurableStore::in_memory().unwrap(),
        )) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    let kernel = Kernel::new(Arc::new(space)).with_clock(Arc::new(HandClock(now.clone())));
    for name in ["alpha", "beta"] {
        for title in ["One", "Two"] {
            sink(
                &kernel,
                &format!("urn:iki:ledger:{name}:append"),
                &[("content", title)],
            );
        }
    }
    // alpha#1 is claimed by lane-a, lane-b waits for it, and lane-a lets go: the item is
    // offered to lane-b alone, until lane-b's place lapses at 190 s (asked at 10 s, for its
    // 120 s poll and the margin).
    sink(
        &kernel,
        "urn:iki:ledger:alpha:claim",
        &[("item", "1"), ("content", "lane-a"), ("lease", "30m")],
    );
    at(10);
    try_as(
        &kernel,
        &worker("alpha", B),
        Verb::Sink,
        "urn:iki:ledger:alpha:wait:item:1",
        &[("content", "lane-b"), ("poll", "120s")],
    )
    .unwrap();
    at(60);
    try_as(
        &kernel,
        &Capability::root(),
        Verb::Delete,
        "urn:iki:ledger:alpha:claim",
        &[("item", "1"), ("from", "lane-a")],
    )
    .unwrap();

    let names = ["alpha", "beta"];
    let someone = reader(&names).with_principal(R).unwrap();
    let lane_b = reader(&names).with_principal(B).unwrap();
    at(61);
    let (list, _) = traced(&kernel, &someone, "application/json");
    assert_eq!(
        ready(&list, "alpha"),
        1,
        "offered to lane-b, not to this reader: {list}"
    );
    assert_eq!(ready(&list, "beta"), 2);
    // The list asks with no waiter, so the offered item is left out for lane-b too; its row is
    // kept apart from this reader's all the same.
    let (list, _) = traced(&kernel, &lane_b, "application/json");
    assert_eq!(ready(&list, "alpha"), 1, "{list}");

    // Before the offer ends nothing changes, and the list is the cached one.
    at(189);
    let (list, events) = traced(&kernel, &someone, "application/json");
    assert_eq!(ready(&list, "alpha"), 1);
    assert_eq!(events.len(), 1);
    assert!(events[0].cache_hit);

    // At its end the item is ready for everyone, with nothing written; beta is not read again.
    at(190);
    let (list, events) = traced(&kernel, &someone, "application/json");
    assert_eq!(ready(&list, "alpha"), 2, "{list}");
    assert_eq!(ready(&list, "beta"), 2);
    let ran = ran(&events);
    assert!(!ran.is_empty(), "the offer's end did not recompute alpha");
    for (target, read) in &ran {
        assert_eq!(
            read,
            &BTreeSet::from(["alpha"]),
            "{target} ran for {read:?}"
        );
    }
}
