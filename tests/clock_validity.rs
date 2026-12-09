//! **Reads that turn on time stay cached until time changes them** (ledger #4762).
//!
//! Since ikigai-core 0.5.9 an endpoint that reads world time through `Invocation::now()` is
//! recomputed on every read ("read the live clock"). `next` and `stalled` read the time only to
//! judge leases, so they compute from operational time and declare themselves valid until the
//! earliest running lease ends. These tests move a hand clock to one millisecond before that
//! instant (a cache hit, the same bytes) and then to the instant itself (recomputed, and the
//! answer has changed by time alone). Inside a temporal corridor that pins time the answer is
//! computed at the pinned instant and stays cached however far the kernel's clock moves.

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use common::*;
use futures::executor::block_on;
use ikigai_core::{
    Capability, Clock, EndpointSpace, Fallback, FixedClock, Iri, Kernel, Request, Scope, Space,
    Time, Verb,
};

/// 2026-09-15T00:00:00Z.
const T0: u64 = 1_789_430_400_000;
const MINUTE: u64 = 60_000;

/// A clock that stays where the test puts it.
#[derive(Clone)]
struct HandClock(Arc<AtomicU64>);

impl HandClock {
    fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for HandClock {
    fn now(&self) -> Time {
        Time::from_millis(self.0.load(Ordering::SeqCst))
    }
}

fn hand_kernel() -> (Kernel, HandClock) {
    let clock = HandClock(Arc::new(AtomicU64::new(T0)));
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(
            ikigai_store::DurableStore::in_memory().expect("an in-memory store"),
        )) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(clock.clone()));
    (kernel, clock)
}

/// One item, claimed on a ten-minute lease at `T0`.
fn claimed_for_ten_minutes() -> (Kernel, HandClock) {
    let (kernel, clock) = hand_kernel();
    append(&kernel, "Ship it", &[]);
    sink(
        &kernel,
        "urn:iki:ledger:claim",
        &[("item", "1"), ("content", "loop"), ("lease", "10m")],
    );
    (kernel, clock)
}

fn read(iri: &str) -> Request {
    Request::new(Verb::Source, Iri::parse(iri).expect("a test IRI"))
}

fn stalled_json(kernel: &Kernel) -> serde_json::Value {
    serde_json::from_str(&source(
        kernel,
        "urn:iki:ledger:stalled",
        &[("as", "application/json")],
    ))
    .expect("JSON")
}

#[test]
fn next_is_a_hit_until_the_lease_ends_and_recomputes_at_that_instant() {
    let (kernel, clock) = claimed_for_ten_minutes();
    let root = Capability::root();
    let next = read("urn:iki:ledger:next");

    let first = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(first.contains("claimed by loop"), "{first}");
    assert!(!first.contains("lease expired"), "{first}");
    assert!(
        kernel.is_cached(&next, &root),
        "a ranking with a running lease is cached"
    );

    clock.advance(10 * MINUTE - 1);
    assert!(
        kernel.is_cached(&next, &root),
        "still a hit a millisecond before the lease ends"
    );
    assert_eq!(source(&kernel, "urn:iki:ledger:next", &[]), first);

    clock.advance(1);
    assert!(
        !kernel.is_cached(&next, &root),
        "the lease ending expires the cached ranking"
    );
    let after = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(after.contains("lease expired: claimed by loop"), "{after}");
    // Nothing runs out after this, so the recomputed answer is cached again.
    assert!(kernel.is_cached(&next, &root));
}

#[test]
fn stalled_is_a_hit_until_the_lease_ends_and_recomputes_at_that_instant() {
    let (kernel, clock) = claimed_for_ten_minutes();
    let root = Capability::root();
    let stalled = read("urn:iki:ledger:stalled");

    let first = source(&kernel, "urn:iki:ledger:stalled", &[]);
    assert!(first.contains("no stalled items"), "{first}");
    assert!(kernel.is_cached(&stalled, &root));
    let json = stalled_json(&kernel);
    assert!(json["stalled"].as_array().expect("a list").is_empty());

    clock.advance(10 * MINUTE - 1);
    assert!(
        kernel.is_cached(&stalled, &root),
        "still a hit a millisecond before the lease ends"
    );
    assert_eq!(source(&kernel, "urn:iki:ledger:stalled", &[]), first);
    // The JSON face is the same cached answer: computed at T0, not at this read.
    assert_eq!(stalled_json(&kernel), json);

    clock.advance(1);
    assert!(
        !kernel.is_cached(&stalled, &root),
        "the lease ending expires the cached view"
    );
    let after = stalled_json(&kernel);
    assert_eq!(
        after["stalled"].as_array().expect("a list").len(),
        1,
        "{after}"
    );
    assert_ne!(after["checked_at"], json["checked_at"]);
    let plain = source(&kernel, "urn:iki:ledger:stalled", &[]);
    assert!(plain.contains("1 stalled item(s)"), "{plain}");
    // Nothing runs out after this, so the recomputed answer is cached again.
    assert!(kernel.is_cached(&stalled, &root));
}

#[test]
fn a_write_still_cuts_a_cached_next() {
    let (kernel, _clock) = claimed_for_ten_minutes();
    let root = Capability::root();
    let next = read("urn:iki:ledger:next");
    source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(kernel.is_cached(&next, &root));
    append(&kernel, "Another", &[]);
    assert!(!kernel.is_cached(&next, &root));
}

#[test]
fn inside_a_pinned_corridor_next_is_computed_at_the_instant_and_stays_cached() {
    let (kernel, clock) = claimed_for_ten_minutes();
    let root = Capability::root();
    // Pinned five minutes in: the lease is running at that instant, whatever the kernel's
    // clock reads later.
    let corridor = Scope::empty().with_named_at(
        Iri::parse("urn:ctx:time:then").expect("an IRI"),
        Arc::new(EndpointSpace::new()),
        Arc::new(FixedClock::at(T0 + 5 * MINUTE)),
    );
    let pinned = || {
        let repr = block_on(kernel.issue_in(read("urn:iki:ledger:next"), &root, corridor.clone()))
            .expect("next as of the pinned instant");
        String::from_utf8_lossy(&repr.bytes).into_owned()
    };
    let first = pinned();
    assert!(first.contains("claimed by loop"), "{first}");
    assert!(kernel.is_cached_in(&read("urn:iki:ledger:next"), &root, &corridor));

    clock.advance(60 * MINUTE);
    assert!(
        kernel.is_cached_in(&read("urn:iki:ledger:next"), &root, &corridor),
        "time does not move inside a pinned corridor"
    );
    assert_eq!(pinned(), first);
    // Outside the corridor the same request is answered at the kernel's clock.
    assert!(source(&kernel, "urn:iki:ledger:next", &[]).contains("lease expired: claimed by loop"));
}

const SECOND: u64 = 1_000;

fn join(kernel: &Kernel, holder: &str, ttl: &str) {
    sink(
        kernel,
        "urn:iki:ledger:wait:item:1",
        &[("content", holder), ("ttl", ttl)],
    );
}

/// ★ An offer stops being honored when its place lapses, which can be before the offer ends
/// (offering does not extend `waitExpires`). B joins with a 30 s place at 10 s, A releases at
/// 20 s (an offer to B until 80 s), and B's place lapses at 40 s: a cached `next` must not keep
/// hiding the item as offered past 40 s.
#[test]
fn next_recomputes_when_an_offered_waiters_place_lapses_before_the_offer_ends() {
    let (kernel, clock) = hand_kernel();
    let root = Capability::root();
    append(&kernel, "Ship it", &[]);
    sink(
        &kernel,
        "urn:iki:ledger:claim",
        &[("item", "1"), ("content", "lane-a"), ("lease", "30m")],
    );
    clock.advance(10 * SECOND);
    join(&kernel, "lane-b", "30s");
    clock.advance(10 * SECOND);
    delete(
        &kernel,
        "urn:iki:ledger:claim",
        &[("item", "1"), ("from", "lane-a")],
    );
    let next = read("urn:iki:ledger:next");
    let first = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(first.contains("offered to lane-b"), "{first}");
    assert!(kernel.is_cached(&next, &root));

    // The place lapses at 40 s; a millisecond before, still a hit.
    clock.advance(20 * SECOND - 1);
    assert!(
        kernel.is_cached(&next, &root),
        "a hit just before the lapse"
    );
    assert_eq!(source(&kernel, "urn:iki:ledger:next", &[]), first);

    clock.advance(1);
    assert!(
        !kernel.is_cached(&next, &root),
        "the lapse expires the cached answer"
    );
    let after = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(!after.contains("offered to"), "{after}");
    assert!(after.contains("Ship it"), "the item is ready: {after}");
}

/// ★ An offer nobody recorded (the recorded one ended unclaimed and no sweep ran, so the next
/// waiter is offered the item "now") shows an end that moves with the read, so neither `next`
/// nor the wait list keeps it.
#[test]
fn an_offer_made_up_at_the_read_is_not_kept() {
    let (kernel, clock) = hand_kernel();
    let root = Capability::root();
    append(&kernel, "Ship it", &[]);
    sink(
        &kernel,
        "urn:iki:ledger:claim",
        &[("item", "1"), ("content", "lane-a"), ("lease", "30m")],
    );
    join(&kernel, "lane-b", "10m");
    join(&kernel, "lane-c", "10m");
    delete(
        &kernel,
        "urn:iki:ledger:claim",
        &[("item", "1"), ("from", "lane-a")],
    );
    // B's recorded offer ended at 60 s; nobody swept, so C is offered the item as of the read.
    clock.advance(100 * SECOND);
    let next = read("urn:iki:ledger:next");
    let shown = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(shown.contains("offered to lane-c"), "{shown}");
    assert!(
        !kernel.is_cached(&next, &root),
        "an end that moves with the read is not cached"
    );
    let queue = read("urn:iki:ledger:wait:item:1");
    source(&kernel, "urn:iki:ledger:wait:item:1", &[]);
    assert!(!kernel.is_cached(&queue, &root));
}
