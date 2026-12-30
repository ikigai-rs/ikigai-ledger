//! **The principal-independent reads, shared by scope set** (ledger #5017; the design is
//! `docs/design/shared-answers-by-scope.md` in `ikigai-gonk`).
//!
//! Nine reads declare `Sharing::ScopeSet` on their `Source`: two callers whose capabilities
//! hold the same scopes apart from the principal share one cache entry, and the kernel
//! invokes the endpoint with the principal attenuated away. The security claim every test here
//! serves: no caller receives bytes computed under a grant wider than their own.
//!
//! Each read goes through `Kernel::issue_traced`, so a hit is a hit: one trace event, marked
//! `cache_hit`. Equal bytes alone could not tell a shared entry from a second evaluation.

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use common::*;
use ikigai_core::{
    Capability, Clock, Fallback, Iri, Kernel, Request, Space, Time, TraceEvent, Tracer, Verb,
};

const A: &str = "urn:iki:gonk:client:aaaa";
const B: &str = "urn:iki:gonk:client:bbbb";
const C: &str = "urn:iki:gonk:client:cccc";
const T0: u64 = 1_789_430_400_000;

struct HandClock(Arc<AtomicU64>);

impl Clock for HandClock {
    fn now(&self) -> Time {
        Time::from_millis(self.0.load(Ordering::SeqCst))
    }
}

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

fn hand_kernel() -> (Kernel, Arc<AtomicU64>) {
    let now = Arc::new(AtomicU64::new(T0));
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(
            ikigai_store::DurableStore::in_memory().unwrap(),
        )) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    let kernel = Kernel::new(Arc::new(space)).with_clock(Arc::new(HandClock(now.clone())));
    (kernel, now)
}

/// The grant a door mints: `verbs` on each ledger, with its store halves.
fn grant(ledgers: &[&str], verbs: &[&str]) -> Capability {
    let mut scopes = Vec::new();
    for ledger in ledgers {
        for verb in verbs {
            scopes.push(format!("urn:cap:ledger:{verb}:{ledger}"));
        }
        scopes.push(graph_read(ledger));
        scopes.push(graph_write(ledger));
    }
    Capability::scoped(scopes)
}

fn reader(ledgers: &[&str], principal: &str) -> Capability {
    grant(ledgers, &["read"]).with_principal(principal).unwrap()
}

/// The bytes, and whether the read was a cache hit.
fn read_as(
    kernel: &Kernel,
    capability: &Capability,
    iri: &str,
    args: &[(&str, &str)],
) -> (Vec<u8>, bool) {
    let trace = Arc::new(Trace::default());
    let mut request = Request::new(Verb::Source, Iri::parse(iri).unwrap());
    for (name, value) in args {
        request = request.with_arg(
            *name,
            ikigai_core::ArgRef::Inline(value.as_bytes().to_vec()),
        );
    }
    let repr = futures::executor::block_on(kernel.issue_traced(request, capability, trace.clone()))
        .unwrap_or_else(|e| panic!("{iri} {args:?}: {e}"));
    let events = trace.0.lock().unwrap();
    let hit = events.len() == 1 && events[0].cache_hit;
    (repr.bytes, hit)
}

/// Every declared read, in its bare and its named-ledger form where it has both.
fn declared_reads(ledger: &str) -> Vec<(String, Vec<(&'static str, &'static str)>)> {
    let mut reads = vec![
        ("urn:iki:ledger:ledgers".to_string(), vec![]),
        (
            "urn:iki:ledger:ledgers".to_string(),
            vec![("as", "application/json")],
        ),
        ("urn:iki:ledger:policy:leverage".to_string(), vec![]),
        ("urn:iki:ledger:lifecycle:kata-flight".to_string(), vec![]),
    ];
    for base in [
        "urn:iki:ledger:".to_string(),
        format!("urn:iki:ledger:{ledger}:"),
    ] {
        for (tail, args) in [
            ("items", vec![]),
            ("items", vec![("as", "application/json")]),
            ("count", vec![]),
            ("counts", vec![]),
            ("item:1", vec![]),
            ("item:1", vec![("as", "application/json")]),
            ("item:1:history", vec![]),
            ("doctor", vec![]),
        ] {
            reads.push((format!("{base}{tail}"), args));
        }
    }
    reads
}

/// ★ Each declared read, asked by two principals with equal scope sets: one evaluation,
/// byte-equal answers. Both the bare (`default`) and the named-ledger forms.
#[test]
fn each_declared_read_is_evaluated_once_for_two_principals_with_equal_scopes() {
    let (kernel, _) = hand_kernel();
    for ledger in ["default", "acme"] {
        sink(
            &kernel,
            &format!("urn:iki:ledger:{ledger}:append"),
            &[("content", "Shared answer")],
        );
        sink(
            &kernel,
            &format!("urn:iki:ledger:{ledger}:comment"),
            &[("item", "1"), ("content", "a comment")],
        );
    }
    let a = reader(&["default", "acme"], A);
    let b = reader(&["default", "acme"], B);
    for (iri, args) in declared_reads("acme") {
        let (first, _) = read_as(&kernel, &a, &iri, &args);
        let (second, hit) = read_as(&kernel, &b, &iri, &args);
        assert_eq!(
            String::from_utf8_lossy(&first),
            String::from_utf8_lossy(&second),
            "{iri} {args:?} answered B differently from A"
        );
        assert!(
            hit,
            "{iri} {args:?} was evaluated again for B: it is not shared by scope set"
        );
    }
}

/// A different scope set never shares, even for a declared read: the key is the whole
/// remaining scope set.
#[test]
fn a_declared_read_is_not_shared_across_different_scope_sets() {
    let (kernel, _) = hand_kernel();
    append(&kernel, "Shared answer", &[]);
    let a = reader(&["default"], A);
    let wider = grant(&["default"], &["read", "comment"])
        .with_principal(B)
        .unwrap();
    let (first, _) = read_as(&kernel, &a, "urn:iki:ledger:items", &[]);
    let (second, hit) = read_as(&kernel, &wider, "urn:iki:ledger:items", &[]);
    assert_eq!(first, second);
    assert!(!hit, "a wider scope set was served A's entry");
}

/// `default#1` blocks `beta#1`: `default`'s item names a `beta` item, whose title a reader of
/// `beta` sees on the row and a reader of `default` alone does not.
fn linked(kernel: &Kernel) {
    append(kernel, "Ship the default flag", &[]);
    sink(
        kernel,
        "urn:iki:ledger:beta:append",
        &[("content", "Beta secret title")],
    );
    sink(
        kernel,
        "urn:iki:ledger:default:link",
        &[
            ("item", "1"),
            ("content", "urn:iki:ledger:beta:item:1"),
            ("type", "blocks"),
        ],
    );
}

/// ★ Cross-ledger enrichment (`endpoints/across.rs`): a reader of `default` and `beta` and a
/// reader of `default` only never share, in either order, and the narrow one never sees a
/// `beta` row.
#[test]
fn cross_ledger_enrichment_is_never_shared_with_a_narrower_reader() {
    let reads: [(&str, &[(&str, &str)]); 4] = [
        ("urn:iki:ledger:item:1", &[]),
        ("urn:iki:ledger:item:1", &[("as", "application/json")]),
        ("urn:iki:ledger:items", &[]),
        ("urn:iki:ledger:items", &[("as", "application/json")]),
    ];
    for wide_first in [true, false] {
        let (kernel, _) = hand_kernel();
        linked(&kernel);
        let wide = reader(&["default", "beta"], A);
        let narrow = reader(&["default"], B);
        for (iri, args) in reads {
            let order = if wide_first {
                [(&wide, "wide"), (&narrow, "narrow")]
            } else {
                [(&narrow, "narrow"), (&wide, "wide")]
            };
            let mut answers = Vec::new();
            for (i, (cap, who)) in order.into_iter().enumerate() {
                let (bytes, hit) = read_as(&kernel, cap, iri, args);
                if i == 1 {
                    assert!(
                        !hit,
                        "{iri} {args:?}: {who} was served the other reader's entry"
                    );
                }
                answers.push((who, String::from_utf8(bytes).unwrap()));
            }
            for (who, text) in &answers {
                if *who == "narrow" {
                    assert!(
                        !text.contains("Beta secret title"),
                        "{iri} {args:?}: the reader of default alone saw a beta row: {text}"
                    );
                }
            }
        }
    }
}

/// `acme#1` held by lane-a (as A) with lane-b (as B) waiting; lane-a releases, so the item is
/// offered to lane-b and the offer stands.
fn standing_offer(kernel: &Kernel, now: &AtomicU64) {
    for title in ["Release mutex", "Another item"] {
        sink(kernel, "urn:iki:ledger:acme:append", &[("content", title)]);
    }
    let worker = |p: &str| {
        grant(&["acme"], &["read", "claim", "comment"])
            .with_principal(p)
            .unwrap()
    };
    try_as(
        kernel,
        &worker(A),
        Verb::Sink,
        "urn:iki:ledger:acme:claim",
        &[("item", "1"), ("content", "lane-a"), ("lease", "30m")],
    )
    .unwrap();
    now.store(T0 + 10_000, Ordering::SeqCst);
    try_as(
        kernel,
        &worker(B),
        Verb::Sink,
        "urn:iki:ledger:acme:wait:item:1",
        &[("content", "lane-b"), ("poll", "2m")],
    )
    .unwrap();
    now.store(T0 + 60_000, Ordering::SeqCst);
    try_as(
        kernel,
        &worker(A),
        Verb::Delete,
        "urn:iki:ledger:acme:claim",
        &[("item", "1"), ("from", "lane-a")],
    )
    .unwrap();
    let queue = try_as(
        kernel,
        &worker(A),
        Verb::Source,
        "urn:iki:ledger:acme:wait:item:1",
        &[("as", "application/json")],
    )
    .unwrap();
    let queue: serde_json::Value = serde_json::from_str(&queue).unwrap();
    assert_eq!(queue["offer"]["waiter"], "lane-b", "{queue}");
}

/// ★ The list of ledgers counts what is ready through `dispatch_ready`, which passes the
/// caller's principal to `wait::exclude_offered`. The list names no waiter, and without one an
/// offered item is left out for everybody, so the answer cannot depend on who asks. Each
/// caller is asked on its OWN kernel, so every answer here is computed, not shared: a
/// standing offer to a waiter under A, read as A, as B and with no principal, gives the same
/// bytes.
#[test]
fn the_list_of_ledgers_with_a_standing_offer_is_the_same_for_every_principal() {
    let callers: [(&str, Option<&str>); 3] = [("A", Some(A)), ("B", Some(B)), ("none", None)];
    for face in [&[][..], &[("as", "application/json")][..]] {
        let mut answers = Vec::new();
        for (who, principal) in callers {
            let (kernel, now) = hand_kernel();
            standing_offer(&kernel, &now);
            let cap = match principal {
                Some(p) => reader(&["acme"], p),
                None => grant(&["acme"], &["read"]),
            };
            let (bytes, hit) = read_as(&kernel, &cap, "urn:iki:ledger:ledgers", face);
            assert!(!hit, "a fresh kernel cannot hit");
            answers.push((who, String::from_utf8(bytes).unwrap()));
        }
        for (who, text) in &answers[1..] {
            assert_eq!(
                &answers[0].1, text,
                "{face:?}: A and {who} read different lists"
            );
        }
        if face.is_empty() {
            assert!(answers[0].1.contains("acme"), "{}", answers[0].1);
        } else {
            let doc: serde_json::Value = serde_json::from_str(&answers[0].1).unwrap();
            let text = doc.to_string();
            // Two open items, one offered to lane-b: one is ready, for everybody.
            assert!(
                text.contains("\"ready\":1"),
                "the offered item is counted as ready: {text}"
            );
        }
    }
}

/// ★ `next` is NOT declared: with a standing offer it still answers each waiter differently,
/// on one kernel, the offered waiter's answer never served to another.
#[test]
fn next_with_a_standing_offer_still_answers_each_waiter_differently() {
    let (kernel, now) = hand_kernel();
    standing_offer(&kernel, &now);
    let next = |p: &str, waiter: &str| -> serde_json::Value {
        let (bytes, _) = read_as(
            &kernel,
            &reader(&["acme"], p),
            "urn:iki:ledger:acme:next",
            &[("waiter", waiter), ("as", "application/json")],
        );
        serde_json::from_slice(&bytes).unwrap()
    };
    let ids = |doc: &serde_json::Value| -> Vec<String> {
        doc["ranking"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .map(|r| r["item"]["number"].to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    // The waiter the offer names, as its own principal, is offered the item first.
    let offered = next(B, "lane-b");
    // The same waiter name under another principal is not: naming a waiter is not being it.
    let spoofed = next(C, "lane-b");
    // Another principal with the same scopes, as itself.
    let other = next(A, "lane-a");
    assert_ne!(offered, spoofed, "next served lane-b's offer to C");
    assert_ne!(ids(&offered), ids(&spoofed), "{offered}\n{spoofed}");
    assert_eq!(
        ids(&spoofed),
        ids(&other),
        "both strangers see the item excluded"
    );
    assert!(
        ids(&offered).len() > ids(&other).len(),
        "{offered}\n{other}"
    );
}

/// ★ The conformance entry: the declared set is exactly this list. Adding or removing a
/// declaration fails here until the list changes with it, and `next`, claims, a claim's notes
/// and every write stay out.
#[test]
fn declared_scope_set_reads_are_the_listed_ones() {
    let (kernel, _) = hand_kernel();
    let mut declared: Vec<String> = kernel
        .shared_actions()
        .expect("the bindings enumerate")
        .into_iter()
        .filter(|(pattern, _, _, _)| pattern.starts_with("urn:iki:ledger:"))
        .map(|(_, id, verb, level)| {
            assert_eq!(verb, Verb::Source, "{id}");
            assert_eq!(level, ikigai_core::Sharing::ScopeSet, "{id}");
            id
        })
        .collect();
    declared.sort();
    declared.dedup();
    let mut listed = vec![
        "ledger-count",
        "ledger-counts",
        "ledger-doctor",
        "ledger-item",
        "ledger-item-history",
        "ledger-items",
        "ledger-ledgers",
        "ledger-lifecycle",
        "ledger-policy",
    ];
    listed.sort();
    assert_eq!(declared, listed);
}
