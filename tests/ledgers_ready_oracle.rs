//! Ledger #5467: the list of ledgers counts each row's ready items from small reads
//! (`select::ready_exceptions`), not from the whole readiness read behind `next`. The count and the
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

/// The hooks are process-wide, so the runs in this file take turns.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const TITLE: &str = "http://purl.org/dc/terms/title";
const TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// One hand edit no operation makes (ledger #5503), on item `n` of `name`, written straight to
/// the store: the list must still count what the whole read counts.
fn damage(kernel: &Kernel, kind: u64, name: &str, n: &str, step: usize) -> &'static str {
    let g = format!("<urn:iki:ledger:graph:{name}>");
    let item = format!("?i <{NS}number> {n}");
    let (what, update) = match kind {
        0 => (
            "lose title",
            format!("DELETE {{ GRAPH {g} {{ ?i <{TITLE}> ?t }} }} WHERE {{ GRAPH {g} {{ {item} ; <{TITLE}> ?t }} }}"),
        ),
        1 => (
            "lose number",
            format!("DELETE {{ GRAPH {g} {{ ?i <{NS}number> {n} }} }} WHERE {{ GRAPH {g} {{ {item} }} }}"),
        ),
        2 => (
            "lose type",
            format!("DELETE {{ GRAPH {g} {{ ?i <{TYPE}> <{NS}Item> }} }} WHERE {{ GRAPH {g} {{ {item} }} }}"),
        ),
        3 => (
            "stray open subject",
            format!("INSERT DATA {{ GRAPH {g} {{ <urn:example:stray:{step}> <{NS}status> <{NS}open> }} }}"),
        ),
        4 => (
            "two deferred",
            format!("INSERT {{ GRAPH {g} {{ ?i <{NS}deferred> true , false }} }} WHERE {{ GRAPH {g} {{ {item} }} }}"),
        ),
        5 => (
            "two claims",
            format!("INSERT {{ GRAPH {g} {{ ?i <{NS}claimedBy> <urn:example:claim:a:{step}> , <urn:example:claim:b:{step}> }} }} WHERE {{ GRAPH {g} {{ {item} }} }}"),
        ),
        6 => (
            "link to a missing item",
            format!("INSERT {{ GRAPH {g} {{ ?i <{NS}blocks> <urn:example:missing:{step}> }} }} WHERE {{ GRAPH {g} {{ {item} }} }}"),
        ),
        _ => (
            "both statuses",
            format!("INSERT {{ GRAPH {g} {{ ?i <{NS}status> <{NS}open> , <{NS}closed> }} }} WHERE {{ GRAPH {g} {{ {item} }} }}"),
        ),
    };
    sink(kernel, "urn:iki:store:update", &[("content", &update)]);
    what
}

/// What one run saw: the operations that succeeded, rows compared, rows from the small reads,
/// rows with an offer's deadline, lists refused.
type Seen = (BTreeMap<&'static str, usize>, usize, usize, usize, usize);

/// `steps` random writes from `seed`, with a hand edit every `damage_every` steps when set.
fn run(seed: u64, steps: usize, damage_every: Option<usize>) -> Seen {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    hooks::READY_MISMATCHES.lock().unwrap().clear();
    let compared0 = hooks::READY_COMPARED.load(Ordering::SeqCst);
    let small0 = hooks::READY_SMALL.load(Ordering::SeqCst);
    let deadlines0 = hooks::READY_WITH_DEADLINE.load(Ordering::SeqCst);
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
    let mut done: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut refused_lists = 0usize;
    let mut rng = Lcg(seed);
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
        let op = match damage_every {
            Some(every) if step % every == every - 1 => {
                damage(&kernel, (step / every) as u64 % 8, name, &n, step)
            }
            _ => op,
        };
        if result.is_ok() {
            *done.entry(op).or_default() += 1;
        }
        // A `blocks` cycle, made on purpose once: the list refuses as the whole read does.
        if seed == 5467 && step == steps / 2 {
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
    (
        done,
        hooks::READY_COMPARED.load(Ordering::SeqCst) - compared0,
        hooks::READY_SMALL.load(Ordering::SeqCst) - small0,
        hooks::READY_WITH_DEADLINE.load(Ordering::SeqCst) - deadlines0,
        refused_lists,
    )
}

#[test]
fn the_count_from_small_reads_is_the_whole_reads_after_every_write() {
    let (done, compared, small, deadlines, refused_lists) = run(5467, 400, None);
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

/// Other seeds: the same demand, without the minimums one seed was tuned to.
#[test]
fn the_count_holds_for_other_seeds() {
    for seed in [1, 2024, 5503] {
        let (done, compared, small, _, refused) = run(seed, 120, None);
        println!("seed {seed}: {done:?}; compared {compared}, small {small}, refused {refused}");
        assert!(small > 0, "seed {seed}: no row took the small reads");
    }
}

/// Damaged data (ledger #5503): an item losing its title, number or type, a stray subject with
/// status open, two `deferred` values, two claims, a link to a missing item and an item with
/// both statuses, each written by hand between operations. After every write the count and its
/// instant are the whole read's.
#[test]
fn the_count_holds_on_damaged_data() {
    for seed in [5503, 77] {
        let (done, compared, small, _, refused) = run(seed, 160, Some(5));
        println!("seed {seed}: {done:?}; compared {compared}, small {small}, refused {refused}");
        for what in [
            "lose title",
            "lose number",
            "lose type",
            "stray open subject",
            "two deferred",
            "two claims",
            "link to a missing item",
            "both statuses",
        ] {
            assert!(
                done.contains_key(what),
                "seed {seed}: no `{what}`: {done:?}"
            );
        }
        assert!(small > 0, "seed {seed}: no row took the small reads");
    }
}

/// Ledger #5503: an open item that also has a closed status, a hand edit no operation writes.
/// The small reads count it among the open, and so does the whole read: it picks `open` over any
/// other status of one subject (`model::prefer`, ledger #5112). If that choice ever changes, the
/// comparison here fails before the count drifts.
#[test]
fn an_item_with_both_statuses_is_counted_as_the_whole_read_counts_it() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    hooks::READY_MISMATCHES.lock().unwrap().clear();
    hooks::COMPARE_READY.store(true, Ordering::SeqCst);
    let kernel = kernel();
    for i in 0..3 {
        sink(
            &kernel,
            "urn:iki:ledger:alpha:append",
            &[("content", &format!("Item {i}"))],
        );
    }
    let before = source(
        &kernel,
        "urn:iki:ledger:ledgers",
        &[("as", "application/json")],
    );
    damage(&kernel, 7, "alpha", "2", 0);
    let after = source(
        &kernel,
        "urn:iki:ledger:ledgers",
        &[("as", "application/json")],
    );
    let ready = |body: &str| {
        serde_json::from_str::<serde_json::Value>(body).unwrap()["ledgers"][0]["ready"].clone()
    };
    let mismatches = hooks::READY_MISMATCHES.lock().unwrap().clone();
    assert!(mismatches.is_empty(), "{mismatches:#?}");
    assert_eq!(ready(&before), 3);
    assert_eq!(ready(&after), 3, "{after}");
}

/// What each exception's own clause keeps, one shape at a time (review of ledger #5503): each
/// fails when that clause is dropped, which the random runs do not show.
#[test]
fn each_clause_of_the_exceptions_counts_as_the_whole_read_does() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    hooks::COMPARE_READY.store(true, Ordering::SeqCst);
    let mirror = |fields: &str| {
        format!("INSERT {{ GRAPH <urn:iki:ledger:graph:alpha> {{ <urn:x:m> a <{NS}Mirror> ; <{NS}linkType> <{NS}blocks> ; <{NS}onItem> ?i ; <{NS}subjectOpen> true {fields} }} }} WHERE {{ GRAPH <urn:iki:ledger:graph:alpha> {{ ?i <{NS}number> 2 }} }}")
    };
    let blocker = |lost: &str| {
        format!("DELETE {{ GRAPH <urn:iki:ledger:graph:alpha> {{ ?a {lost} ?t }} }} INSERT {{ GRAPH <urn:iki:ledger:graph:alpha> {{ ?a <{NS}blocks> ?b }} }} WHERE {{ GRAPH <urn:iki:ledger:graph:alpha> {{ ?a <{NS}number> 1 ; {lost} ?t . ?b <{NS}number> 2 }} }}")
    };
    let cycle = format!("INSERT {{ GRAPH <urn:iki:ledger:graph:alpha> {{ ?a <{NS}blocks> ?b . ?b <{NS}blocks> ?a }} }} WHERE {{ GRAPH <urn:iki:ledger:graph:alpha> {{ ?a <{NS}number> 1 . ?b <{NS}number> 2 }} }}");
    for (what, update, ready) in [
        (
            "a removed link's mirror",
            mirror(&format!(
                "; <{NS}mirrorOf> <urn:x:b> ; <{NS}linkPresent> false"
            )),
            Some(3),
        ),
        (
            "a mirror naming no subject",
            mirror(&format!("; <{NS}linkPresent> true")),
            Some(3),
        ),
        (
            "a present mirror",
            mirror(&format!(
                "; <{NS}mirrorOf> <urn:x:b> ; <{NS}linkPresent> true"
            )),
            Some(2),
        ),
        (
            "a blocker with no title",
            blocker(&format!("<{TITLE}>")),
            Some(2),
        ),
        ("a cycle and no ready condition", cycle, None),
    ] {
        hooks::READY_MISMATCHES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let kernel = kernel();
        for i in 0..3 {
            sink(
                &kernel,
                "urn:iki:ledger:alpha:append",
                &[("content", &format!("Item {i}"))],
            );
        }
        sink(&kernel, "urn:iki:store:update", &[("content", &update)]);
        let list = try_as(
            &kernel,
            &Capability::root(),
            Verb::Source,
            "urn:iki:ledger:ledgers",
            &[("as", "application/json")],
        );
        match ready {
            Some(n) => {
                let body: serde_json::Value = serde_json::from_str(&list.unwrap()).unwrap();
                assert_eq!(body["ledgers"][0]["ready"], n, "{what}");
            }
            None => assert!(list.unwrap_err().to_string().contains("cycle"), "{what}"),
        }
        let mismatches = hooks::READY_MISMATCHES.lock().unwrap().clone();
        assert!(mismatches.is_empty(), "{what}: {mismatches:#?}");
    }
}
