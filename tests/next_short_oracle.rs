//! Ledger #5114: `next limit=N excluded=none` with no filter, under a policy that ranks from
//! keys, finds its first N ready items from small reads (`select::ready_exceptions`, the offers
//! and one read of the ranking keys) instead of the whole readiness read. Its answers must be
//! the whole read's, byte for byte, with an expiry no later. This test makes random writes of
//! every kind that moves an item in or out of the ready set (kinds of exclusion, `blocks` within
//! and across ledgers and cycles, ready conditions with open and closed parties, deferrals and
//! two `deferred` values, leases running and run out, hand-backs inside their grace, offers and
//! live waiters, two priorities on one item, no priority, equal times, closed history) and hand
//! edits, moves the clock, and after each step asks every `limit=` from 1 to 5 on every face
//! twice: on the short path and with it turned off (`test_hooks::NO_SHORT_NEXT`), through a
//! kernel that caches nothing.

mod common;
use common::*;
use futures::executor::block_on;
use ikigai_core::{
    ArgRef, CachePolicy, Capability, Clock, EntryFacts, Expiry, Fallback, Iri, Kernel, Request,
    Space, Time, Verb,
};
use ikigai_ledger::select::test_hooks as hooks;
use ikigai_store::DurableStore;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const T0: u64 = 1_789_430_400_000;
const NAMES: [&str; 2] = ["alpha", "beta"];
const PRINCIPALS: [&str; 2] = ["urn:iki:gonk:client:aaaa", "urn:iki:gonk:client:bbbb"];
const FACES: [&str; 3] = ["text/plain", "application/json", "text/turtle"];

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

struct NoCache;
impl CachePolicy for NoCache {
    fn admit(&self, _candidate: &EntryFacts<'_>) -> bool {
        false
    }
    fn victim(&self, _resident: &[EntryFacts<'_>]) -> Option<usize> {
        None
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

/// The grant list `README.md` publishes for one ledger, written out as `tests/grants.rs` does.
fn published_grants(ledger: &str) -> Capability {
    Capability::scoped([
        format!("urn:cap:ledger:read:{ledger}"),
        format!("urn:cap:ledger:write:{ledger}"),
        format!("urn:cap:ledger:delete:{ledger}"),
        format!("urn:cap:ledger:purge:{ledger}"),
        graph_read(ledger),
        graph_write(ledger),
        graveyard_write(ledger),
        graveyard_read(ledger),
        session_read(ledger),
        session_write(ledger),
    ])
}

/// The hook is process-wide, so the runs in this file take turns.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const TITLE: &str = "http://purl.org/dc/terms/title";
const MODIFIED: &str = "http://purl.org/dc/terms/modified";
const TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// One `next` and its expiry, or its refusal in words.
fn next(
    kernel: &Kernel,
    cap: &Capability,
    name: &str,
    args: &[(&str, &str)],
) -> Result<(String, Expiry), String> {
    let request = args.iter().fold(
        Request::new(
            Verb::Source,
            Iri::parse(format!("urn:iki:ledger:{name}:next")).unwrap(),
        ),
        |request, (name, value)| request.with_arg(*name, ArgRef::Inline(value.as_bytes().to_vec())),
    );
    block_on(kernel.issue(request, cap))
        .map(|repr| {
            (
                String::from_utf8_lossy(&repr.bytes).into_owned(),
                repr.expiry,
            )
        })
        .map_err(|e| e.to_string())
}

/// Whether `short` expires no later than `whole`.
fn no_later(short: Expiry, whole: Expiry) -> bool {
    match (short, whole) {
        (Expiry::Always, _) => true,
        (Expiry::At(a), Expiry::At(b)) => a <= b,
        (Expiry::At(_), Expiry::Never) => true,
        (Expiry::Never, Expiry::Never) => true,
        _ => false,
    }
}

/// What one run saw: the operations that succeeded, answers compared, answers that took the
/// short path, short answers with an instant they expire at, refusals.
type Seen = (BTreeMap<&'static str, usize>, usize, usize, usize, usize);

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
        7 => (
            "second priority",
            format!("INSERT {{ GRAPH {g} {{ ?i <{NS}priority> {} }} }} WHERE {{ GRAPH {g} {{ {item} }} }}", step % 5),
        ),
        8 => (
            "priority",
            format!("INSERT {{ GRAPH {g} {{ ?i <{NS}priority> {} }} }} WHERE {{ GRAPH {g} {{ {item} FILTER NOT EXISTS {{ ?i <{NS}priority> ?p }} }} }}", step % 4),
        ),
        9 => (
            "equal times",
            format!("DELETE {{ GRAPH {g} {{ ?i <{MODIFIED}> ?m }} }} INSERT {{ GRAPH {g} {{ ?i <{MODIFIED}> \"2026-09-15T00:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime> }} }} WHERE {{ GRAPH {g} {{ {item} OPTIONAL {{ ?i <{MODIFIED}> ?m }} }} }}"),
        ),
        _ => (
            "both statuses",
            format!("INSERT {{ GRAPH {g} {{ ?i <{NS}status> <{NS}open> , <{NS}closed> }} }} WHERE {{ GRAPH {g} {{ {item} }} }}"),
        ),
    };
    sink(kernel, "urn:iki:store:update", &[("content", &update)]);
    what
}

/// Ask every question twice, on the short path and off it, and demand the same answer.
fn compare(kernel: &Kernel, step: usize, op: &str, seen: &mut Seen) {
    let root = Capability::root();
    for name in NAMES {
        let published = published_grants(name);
        for limit in ["1", "2", "3", "4", "5"] {
            for face in FACES {
                let caps: Vec<&Capability> = if limit == "1" {
                    vec![&root, &published]
                } else {
                    vec![&root]
                };
                for cap in caps {
                    let args = [("limit", limit), ("excluded", "none"), ("as", face)];
                    hooks::NO_SHORT_NEXT.store(true, Ordering::SeqCst);
                    let whole = next(kernel, cap, name, &args);
                    hooks::NO_SHORT_NEXT.store(false, Ordering::SeqCst);
                    let before = hooks::SHORT_NEXTS.load(Ordering::SeqCst);
                    let short = next(kernel, cap, name, &args);
                    let took = hooks::SHORT_NEXTS.load(Ordering::SeqCst) > before;
                    seen.1 += 1;
                    match (&short, &whole) {
                        (Ok((s, se)), Ok((w, we))) => {
                            assert_eq!(
                                s, w,
                                "after {op} (step {step}), {name} limit={limit} as={face}"
                            );
                            assert!(
                                no_later(*se, *we),
                                "after {op} (step {step}), {name} limit={limit} as={face}: \
                                 short expires {se:?}, whole {we:?}"
                            );
                            if took {
                                seen.2 += 1;
                                if matches!(se, Expiry::At(_)) {
                                    seen.3 += 1;
                                }
                            }
                        }
                        (Err(s), Err(w)) => {
                            assert_eq!(s, w, "after {op} (step {step}): refusals differ");
                            seen.4 += 1;
                        }
                        _ => panic!(
                            "after {op} (step {step}), {name} limit={limit} as={face}: \
                             short {short:?}, whole {whole:?}"
                        ),
                    }
                }
            }
        }
    }
}

/// `steps` random writes from `seed`, with a hand edit every `damage_every` steps when set.
fn run(seed: u64, steps: usize, damage_every: Option<usize>) -> Seen {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let now = Arc::new(AtomicU64::new(T0));
    let ledger = ikigai_ledger::space_with(
        ikigai_ledger::SpaceConfig::default()
            .evidence_kinds(ikigai_ledger::condition::shipped_evidence_kinds()),
    );
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ledger) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(Hand(Arc::clone(&now))))
            .with_cache_policy(Arc::new(NoCache));

    let mut items: BTreeMap<&str, u64> = BTreeMap::new();
    for name in NAMES {
        for i in 0..8 {
            let p = (i % 6).to_string();
            let mut args = vec![("content", "Item")];
            if i % 6 != 5 {
                args.push(("priority", p.as_str()));
            }
            sink(&kernel, &format!("urn:iki:ledger:{name}:append"), &args);
        }
        items.insert(name, 8);
    }
    let root = Capability::root();
    let mut seen: Seen = (BTreeMap::new(), 0, 0, 0, 0);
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
        let (low, high) = if n.parse::<u64>().unwrap() <= m.parse::<u64>().unwrap() {
            (n.clone(), m.clone())
        } else {
            (m.clone(), n.clone())
        };
        let (op, result) = match rng.next(17) {
            0 => {
                items.insert(name, count + 1);
                let priority = (rng.next(6)).to_string();
                let mut args = vec![("content", "More")];
                if priority != "5" {
                    args.push(("priority", priority.as_str()));
                }
                (
                    "append",
                    try_as(&kernel, &root, Verb::Sink, &at("append"), &args),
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
                damage(&kernel, (step / every) as u64 % 11, name, &n, step)
            }
            _ => op,
        };
        if result.is_ok() {
            *seen.0.entry(op).or_default() += 1;
        }
        // A `blocks` cycle, made on purpose once: both paths refuse in the same words.
        if step == steps / 2 {
            for (from, to) in [("1", "2"), ("2", "1")] {
                let _ = try_as(
                    &kernel,
                    &root,
                    Verb::Sink,
                    "urn:iki:ledger:alpha:link",
                    &[("item", from), ("content", to), ("type", "blocks")],
                );
            }
            compare(&kernel, step, "cycle", &mut seen);
            let _ = try_as(
                &kernel,
                &root,
                Verb::Sink,
                "urn:iki:ledger:alpha:close",
                &[("item", "1")],
            );
        }
        compare(&kernel, step, op, &mut seen);
    }
    seen
}

/// `NEXT_ORACLE_STEPS` when set, else `default`: a longer run by hand.
fn steps(default: usize) -> usize {
    std::env::var("NEXT_ORACLE_STEPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

#[test]
fn the_short_path_answers_as_the_whole_read_after_every_write() {
    let (done, compared, short, dated, refused) = run(5114, steps(36), None);
    println!(
        "{done:?}; compared {compared}, short {short}, short and dated {dated}, refused {refused}"
    );
    for op in [
        "append",
        "claim",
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
        "time",
    ] {
        assert!(
            done.get(op).is_some_and(|n| *n > 0),
            "no `{op}` succeeded: {done:?}"
        );
    }
    assert!(
        short > compared / 4,
        "{short} of {compared} answers took the short path"
    );
    assert!(dated > 0, "no short answer had an instant it expires at");
    assert!(refused > 0, "no answer was refused");
}

#[test]
fn the_short_path_holds_on_damaged_data_and_other_seeds() {
    for seed in [1] {
        let (done, compared, short, _, _) = run(seed, steps(24), Some(2));
        println!("seed {seed}: {done:?}; compared {compared}, short {short}");
        for what in [
            "two deferred",
            "two claims",
            "second priority",
            "priority",
            "equal times",
            "both statuses",
        ] {
            assert!(
                done.contains_key(what),
                "seed {seed}: no `{what}`: {done:?}"
            );
        }
        assert!(short > 0, "seed {seed}: no answer took the short path");
    }
}
