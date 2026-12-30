//! Ledger #5467: the list of ledgers counts each row's ready items from small reads
//! (`select::ready_iris`), not from the whole readiness read behind `next`. The count and the
//! instant an offer changes it must be the whole read's. This test makes random writes of every
//! kind that moves an item in or out of the ready set, in two ledgers and across them, reads
//! the list after each, and has the list compare its count with the whole read's for every row
//! (`test_hooks::COMPARE_READY`).

mod common;
use common::*;
use ikigai_core::{Capability, Clock, Fallback, Kernel, Space, Time, Verb};
use ikigai_ledger::select::test_hooks as hooks;
use ikigai_store::DurableStore;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const T0: u64 = 1_789_430_400_000;
const NAMES: [&str; 2] = ["alpha", "beta"];
const PRINCIPALS: [&str; 2] = ["urn:iki:gonk:client:aaaa", "urn:iki:gonk:client:bbbb"];

const READY_ON_CHILDREN: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ; ledger:requires [
    rdfs:label "each child has a CI run" ;
    ledger:partyLink ledger:parent ;
    ledger:evidenceKind kind:github-actions-run
] ."#;

struct Hand(Arc<AtomicU64>);
impl Clock for Hand {
    fn now(&self) -> Time {
        Time::from_millis(self.0.load(Ordering::SeqCst))
    }
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn worker(ledger: &str, principal: &str) -> Capability {
    Capability::scoped([
        format!("urn:cap:ledger:read:{ledger}"),
        format!("urn:cap:ledger:claim:{ledger}"),
        format!("urn:cap:ledger:comment:{ledger}"),
        graph_read(ledger),
        graph_write(ledger),
    ])
    .with_principal(principal)
    .unwrap()
}

#[test]
fn the_count_from_small_reads_is_the_whole_reads_after_every_write() {
    let now = Arc::new(AtomicU64::new(T0));
    let ledger = ikigai_ledger::space_with(
        ikigai_ledger::SpaceConfig::default()
            .evidence_kinds(ikigai_ledger::condition::shipped_evidence_kinds()),
    );
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ledger) as Arc<dyn Space>,
    ]);
    let kernel = Kernel::new(Arc::new(space)).with_clock(Arc::new(Hand(Arc::clone(&now))));
    hooks::COMPARE_READY.store(true, Ordering::SeqCst);

    let mut items: BTreeMap<&str, u64> = BTreeMap::new();
    for name in NAMES {
        for i in 0..8 {
            sink(
                &kernel,
                &format!("urn:iki:ledger:{name}:append"),
                &[("content", &format!("Item {i}"))],
            );
        }
        items.insert(name, 8);
    }
    let root = Capability::root();
    let mut done: BTreeMap<&str, usize> = BTreeMap::new();
    let mut refused_lists = 0usize;
    let mut rng = Lcg(5467);
    let steps = 400;
    for step in 0..steps {
        let name = NAMES[rng.next(2) as usize];
        let other = NAMES.iter().find(|n| **n != name).unwrap();
        let count = items[name];
        let n = (rng.next(count) + 1).to_string();
        let m = (rng.next(count) + 1).to_string();
        let at = |what: &str| format!("urn:iki:ledger:{name}:{what}");
        let who = rng.next(2) as usize;
        let lane = format!("lane-{who}");
        let as_worker = worker(name, PRINCIPALS[who]);
        // Mostly downhill links, so cycles are rare and get broken by the closes below.
        let (low, high) = if n.parse::<u64>().unwrap() <= m.parse::<u64>().unwrap() {
            (n.clone(), m.clone())
        } else {
            (m.clone(), n.clone())
        };
        let (op, result) = match rng.next(17) {
            0 => {
                items.insert(name, count + 1);
                (
                    "append",
                    try_as(
                        &kernel,
                        &root,
                        Verb::Sink,
                        &at("append"),
                        &[("content", "More")],
                    ),
                )
            }
            1 | 2 => {
                let lease = if rng.next(2) == 0 { "1m" } else { "2h" };
                (
                    "claim",
                    try_as(
                        &kernel,
                        &as_worker,
                        Verb::Sink,
                        &at("claim"),
                        &[
                            ("item", &n),
                            ("content", &lane),
                            ("lease", lease),
                            ("early", "true"),
                        ],
                    ),
                )
            }
            3 => (
                "release",
                try_as(
                    &kernel,
                    &root,
                    Verb::Delete,
                    &at("claim"),
                    &[("item", &n), ("from", &lane)],
                ),
            ),
            4 => (
                "close",
                try_as(&kernel, &root, Verb::Sink, &at("close"), &[("item", &n)]),
            ),
            5 => (
                "reopen",
                try_as(&kernel, &root, Verb::Sink, &at("reopen"), &[("item", &n)]),
            ),
            6 => (
                "defer",
                try_as(&kernel, &root, Verb::Sink, &at("defer"), &[("item", &n)]),
            ),
            7 => (
                "undefer",
                try_as(&kernel, &root, Verb::Delete, &at("defer"), &[("item", &n)]),
            ),
            8 | 9 if low != high => (
                "link",
                try_as(
                    &kernel,
                    &root,
                    Verb::Sink,
                    &at("link"),
                    &[("item", &low), ("content", &high), ("type", "blocks")],
                ),
            ),
            10 => (
                "link across",
                try_as(
                    &kernel,
                    &root,
                    Verb::Sink,
                    &format!("urn:iki:ledger:{other}:link"),
                    &[
                        ("item", &format!("{other}#{}", rng.next(items[other]) + 1)),
                        ("content", &format!("{name}#{n}")),
                        ("type", "blocks"),
                    ],
                ),
            ),
            11 => (
                "wait",
                try_as(
                    &kernel,
                    &as_worker,
                    Verb::Sink,
                    &at(&format!("wait:item:{n}")),
                    &[("content", &lane), ("poll", "120s")],
                ),
            ),
            12 => (
                "hand-back",
                try_as(
                    &kernel,
                    &as_worker,
                    Verb::Sink,
                    &at("comment"),
                    &[
                        ("item", &n),
                        ("content", "Evidence: a test"),
                        ("handback", "true"),
                    ],
                ),
            ),
            13 if low != high => (
                "parent",
                try_as(
                    &kernel,
                    &root,
                    Verb::Sink,
                    &at("link"),
                    &[("item", &high), ("content", &low), ("type", "parent")],
                ),
            ),
            14 => (
                "ready condition",
                try_as(
                    &kernel,
                    &root,
                    Verb::Sink,
                    &at(&format!("item:{n}:condition")),
                    &[("when", "ready"), ("content", READY_ON_CHILDREN)],
                ),
            ),
            15 => (
                "comment",
                try_as(
                    &kernel,
                    &root,
                    Verb::Sink,
                    &at("comment"),
                    &[("item", &n), ("content", "a note")],
                ),
            ),
            _ => {
                now.fetch_add(rng.next(240) * 1000, Ordering::SeqCst);
                ("time", Ok(String::new()))
            }
        };
        if result.is_ok() {
            *done.entry(op).or_default() += 1;
        }
        // A `blocks` cycle, made on purpose once: the list refuses as the whole read does.
        if step == steps / 2 {
            for (from, to) in [("1", "2"), ("2", "1")] {
                sink(
                    &kernel,
                    "urn:iki:ledger:alpha:link",
                    &[("item", from), ("content", to), ("type", "blocks")],
                );
            }
            let refused =
                try_as(&kernel, &root, Verb::Source, "urn:iki:ledger:ledgers", &[]).unwrap_err();
            assert!(refused.to_string().contains("cycle"), "{refused}");
            sink(&kernel, "urn:iki:ledger:alpha:close", &[("item", "1")]);
        }
        for cap in [&root, &worker(name, PRINCIPALS[who])] {
            if try_as(
                &kernel,
                cap,
                Verb::Source,
                "urn:iki:ledger:ledgers",
                &[("as", "application/json")],
            )
            .is_err()
            {
                refused_lists += 1;
            }
        }
        let mismatches = hooks::READY_MISMATCHES.lock().unwrap();
        assert!(
            mismatches.is_empty(),
            "after {op} (step {step}): {mismatches:#?}"
        );
    }
    let compared = hooks::READY_COMPARED.load(Ordering::SeqCst);
    let small = hooks::READY_SMALL.load(Ordering::SeqCst);
    let deadlines = hooks::READY_WITH_DEADLINE.load(Ordering::SeqCst);
    println!("{done:?}; rows compared {compared}, from small reads {small}, with an offer's deadline {deadlines}, lists refused {refused_lists}");
    assert!(deadlines > 0, "no row had a standing offer");
    for op in [
        "append",
        "claim",
        "release",
        "close",
        "reopen",
        "defer",
        "undefer",
        "link",
        "link across",
        "wait",
        "hand-back",
        "parent",
        "ready condition",
        "comment",
    ] {
        assert!(
            done.get(op).is_some_and(|n| *n > 0),
            "no `{op}` succeeded: {done:?}"
        );
    }
    assert!(
        small > 300,
        "{small} of {compared} rows took the small reads"
    );
}
