//! Ledger #4139: `items` and `count` hang on their ledgers' own graph threads, not on
//! `urn:iki:store:graph-update`, which every scoped write to ANY graph cuts. On a live server
//! (lease renewals and comments in every ledger) the general thread is cut many times a minute,
//! so a listing hung from it was almost never served from the cache.
//!
//! Each read below goes through `Kernel::issue_traced`, so a hit is a hit: one trace event,
//! marked `cache_hit`, and no store sub-request. Equal bytes alone could not tell a hit from
//! a recomputation.

mod common;
use common::*;
use ikigai_core::{Capability, Iri, Request, TraceEvent, Tracer, Verb};
use std::sync::{Arc, Mutex};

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

/// The reads that must stay cached, for the bound ledger `{ledger}`.
fn reads(ledger: &str) -> Vec<(String, Vec<(&'static str, &'static str)>)> {
    let items = format!("urn:iki:ledger:{ledger}:items");
    let count = format!("urn:iki:ledger:{ledger}:count");
    vec![
        (items.clone(), vec![]),
        (items.clone(), vec![("as", "application/json")]),
        (items.clone(), vec![("as", "text/turtle")]),
        (items, vec![("as", "application/json"), ("limit", "1")]),
        (count.clone(), vec![]),
        (count, vec![("as", "application/json")]),
    ]
}

/// The bytes, whether the read was a cache hit, and how many store sub-requests it issued.
fn read(kernel: &ikigai_core::Kernel, iri: &str, args: &[(&str, &str)]) -> (Vec<u8>, bool, usize) {
    read_as(kernel, &Capability::root(), iri, args)
}

fn read_as(
    kernel: &ikigai_core::Kernel,
    capability: &Capability,
    iri: &str,
    args: &[(&str, &str)],
) -> (Vec<u8>, bool, usize) {
    let trace = Arc::new(Trace::default());
    let mut request = Request::new(Verb::Source, Iri::parse(iri).unwrap());
    for (name, value) in args {
        request = request.with_arg(
            *name,
            ikigai_core::ArgRef::Inline(value.as_bytes().to_vec()),
        );
    }
    let repr = futures::executor::block_on(kernel.issue_traced(request, capability, trace.clone()))
        .unwrap();
    let events = trace.0.lock().unwrap();
    let hit = events.len() == 1 && events[0].cache_hit;
    (repr.bytes, hit, events.len().saturating_sub(1))
}

fn two_ledgers() -> ikigai_core::Kernel {
    let kernel = kernel();
    for ledger in ["alpha", "beta"] {
        sink(
            &kernel,
            &format!("urn:iki:ledger:{ledger}:append"),
            &[("content", "Cache me")],
        );
    }
    kernel
}

#[test]
fn a_write_to_another_ledger_leaves_items_and_count_cached() {
    let kernel = two_ledgers();
    let before: Vec<_> = reads("alpha")
        .iter()
        .map(|(iri, args)| read(&kernel, iri, args).0)
        .collect();
    for (iri, args) in reads("alpha") {
        let (_, hit, _) = read(&kernel, &iri, &args);
        assert!(hit, "{iri} {args:?} must be cached before the write");
    }
    // The writes a live server makes all the time, in ANOTHER ledger: a comment and a claim.
    sink(
        &kernel,
        "urn:iki:ledger:beta:comment",
        &[("item", "1"), ("content", "noise elsewhere")],
    );
    sink(
        &kernel,
        "urn:iki:ledger:beta:claim",
        &[("item", "1"), ("content", "worker-1"), ("lease", "10m")],
    );
    for ((iri, args), bytes) in reads("alpha").into_iter().zip(before) {
        let (after, hit, store) = read(&kernel, &iri, &args);
        assert_eq!(after, bytes, "{iri} {args:?} answered differently");
        assert!(
            hit,
            "{iri} {args:?} recomputed ({store} store sub-requests) after a write to beta"
        );
    }
}

#[test]
fn a_write_to_the_ledger_itself_still_recomputes_items_and_count() {
    let kernel = two_ledgers();
    let before: Vec<_> = reads("alpha")
        .iter()
        .map(|(iri, args)| read(&kernel, iri, args).0)
        .collect();
    sink(
        &kernel,
        "urn:iki:ledger:alpha:append",
        &[("content", "Only alpha changes")],
    );
    for ((iri, args), bytes) in reads("alpha").into_iter().zip(before) {
        let (after, hit, _) = read(&kernel, &iri, &args);
        assert!(!hit, "{iri} {args:?} must recompute after a write to alpha");
        assert_ne!(after, bytes, "{iri} {args:?} served the pre-write answer");
    }
}

/// A union listing reads every selected graph, so a write to any of them recomputes it, and a
/// write to a ledger outside the selection does not.
#[test]
fn a_union_listing_hangs_on_every_selected_ledger_and_no_other() {
    let kernel = two_ledgers();
    sink(
        &kernel,
        "urn:iki:ledger:gamma:append",
        &[("content", "Outside the union")],
    );
    let union = [
        ("urn:iki:ledger:items", vec![("ledgers", "alpha,beta")]),
        (
            "urn:iki:ledger:count",
            vec![("ledgers", "alpha,beta"), ("as", "application/json")],
        ),
    ];
    for (iri, args) in &union {
        read(&kernel, iri, args);
    }
    sink(
        &kernel,
        "urn:iki:ledger:gamma:comment",
        &[("item", "1"), ("content", "noise outside")],
    );
    for (iri, args) in &union {
        assert!(
            read(&kernel, iri, args).1,
            "{iri} {args:?} recomputed after gamma"
        );
    }
    sink(
        &kernel,
        "urn:iki:ledger:beta:append",
        &[("content", "Inside the union")],
    );
    for (iri, args) in &union {
        let (bytes, hit, _) = read(&kernel, iri, args);
        assert!(!hit, "{iri} {args:?} must recompute after beta");
        let text = String::from_utf8(bytes).unwrap();
        assert!(
            text.contains("Inside the union") || text.contains("\"total\":3"),
            "{iri} {args:?}: {text}"
        );
    }
}

/// A write straight at the store's narrow door into this ledger's graph, not through a ledger
/// Sink, still recomputes the listing: the graph's own thread is cut by the store itself.
#[test]
fn a_write_through_the_narrow_door_still_recomputes_the_listing() {
    let kernel = kernel();
    let iri = append_iri(&kernel, "The first item", &[]);
    read(&kernel, "urn:iki:ledger:items", &[]);
    sink(
        &kernel,
        "urn:iki:store:graph-update",
        &[
            ("graph", "urn:iki:ledger:graph:default"),
            (
                "content",
                &format!(
                    "INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ \
                     <{iri}> <https://ikigai-rs.dev/ns/ledger#label> \"out-of-band\" }} }}"
                ),
            ),
        ],
    );
    let (bytes, hit, _) = read(&kernel, "urn:iki:ledger:items", &[]);
    assert!(!hit);
    assert!(String::from_utf8(bytes).unwrap().contains("out-of-band"));
}

/// The measurement behind ledger #4139, as a test: a home page reading one ledger's listing
/// and count between writes to ANOTHER ledger, as a live server's lease renewals and comments
/// make them. Every load after the first is served from the cache, with no store sub-request.
#[test]
fn a_home_page_load_between_writes_elsewhere_issues_no_store_reads() {
    let kernel = two_ledgers();
    for n in 0..20 {
        sink(
            &kernel,
            "urn:iki:ledger:alpha:append",
            &[("content", &format!("Alpha item {n}"))],
        );
    }
    let page = [
        (
            "urn:iki:ledger:alpha:items",
            vec![("as", "application/json")],
        ),
        ("urn:iki:ledger:alpha:count", vec![]),
    ];
    let load = || {
        page.iter()
            .map(|(iri, args)| read(&kernel, iri, args).2)
            .sum::<usize>()
    };
    let first = load();
    let mut store = 0;
    let mut loading = std::time::Duration::ZERO;
    for n in 0..50 {
        sink(
            &kernel,
            "urn:iki:ledger:beta:comment",
            &[("item", "1"), ("content", &format!("renewal {n}"))],
        );
        let started = std::time::Instant::now();
        store += load();
        loading += started.elapsed();
    }
    eprintln!(
        "first load: {first} store sub-requests; 50 loads between beta writes: {store} store \
         sub-requests, {loading:?} loading"
    );
    assert!(first > 0);
    assert_eq!(
        store, 0,
        "a load recomputed after a write to another ledger"
    );
}

#[test]
fn next_with_ready_conditions_depends_on_its_own_graph_and_stays_cached_until_a_write() {
    let kernel = two_ledgers();
    let iri = "urn:iki:ledger:alpha:next";
    let traced = || {
        let trace = Arc::new(Trace::default());
        let repr = futures::executor::block_on(kernel.issue_traced(
            Request::new(Verb::Source, Iri::parse(iri).unwrap()),
            &Capability::root(),
            trace.clone(),
        ))
        .unwrap();
        let mut events = trace.0.lock().unwrap();
        (
            String::from_utf8(repr.bytes).unwrap(),
            std::mem::take(&mut *events),
        )
    };
    let threads = |events: &[TraceEvent]| {
        events
            .iter()
            .find(|e| e.parent.is_none())
            .unwrap()
            .notes
            .iter()
            .filter(|(key, _)| key == ikigai_core::DEPENDS_ON_NOTE)
            .map(|(_, thread)| thread.clone())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let (_, baseline) = traced();
    let graph = ikigai_store::graph_thread("urn:iki:ledger:graph:alpha");
    let expected = std::collections::BTreeSet::from([
        graph,
        iri.to_string(),
        "urn:iki:store:graph-select".to_string(),
        ikigai_store::UPDATE_THREAD.to_string(),
        ikigai_store::LOAD_THREAD.to_string(),
    ]);
    assert_eq!(threads(&baseline), expected);

    let resource = "urn:iki:ledger:alpha:item:1:condition";
    sink(
        &kernel,
        resource,
        &[
            ("when", "ready"),
            (
                "content",
                r#"
        @prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
        [] a ledger:Condition ; ledger:requires [
            rdfs:label "release check" ;
            ledger:partyPrincipal <urn:iki:host:gonk:client:release-job>
        ] .
    "#,
            ),
        ],
    );
    let (held, cold) = traced();
    assert!(held.contains("waiting on its ready condition"), "{held}");
    assert_eq!(threads(&cold), expected, "no added dependency");
    let (_, warm) = traced();
    assert_eq!(warm.len(), 1);
    assert!(warm[0].cache_hit);
    assert_eq!(threads(&warm), expected);
    sink(
        &kernel,
        "urn:iki:ledger:beta:comment",
        &[("item", "1"), ("content", "unrelated")],
    );
    let (still_held, warm) = traced();
    assert_eq!(held, still_held);
    assert_eq!(warm.len(), 1);
    assert!(warm[0].cache_hit);

    let job = Capability::scoped([
        "urn:cap:ledger:comment:alpha".to_string(),
        graph_read("alpha"),
        graph_write("alpha"),
    ])
    .with_principal("urn:iki:host:gonk:client:release-job")
    .unwrap();
    try_as(
        &kernel,
        &job,
        Verb::Sink,
        "urn:iki:ledger:alpha:acknowledgment",
        &[("item", "1"), ("when", "ready"), ("requirement", "1")],
    )
    .unwrap();
    let (offered, cold) = traced();
    assert!(offered.contains("ready: 1"), "{offered}");
    assert!(cold.len() > 1, "acknowledging must invalidate next");
    assert_eq!(threads(&cold), expected);
}

#[test]
fn a_stuck_condition_counts_on_the_inventoried_graphs_thread_only() {
    let kernel = two_ledgers();
    let condition = "urn:iki:ledger:alpha:item:1:condition";
    let next = "urn:iki:ledger:alpha:next";
    let cap = Capability::scoped(["urn:cap:ledger:read:alpha".to_string(), graph_read("alpha")]);
    let inventory = || {
        read_as(
            &kernel,
            &cap,
            "urn:iki:ledger:ledgers",
            &[("as", "application/json")],
        )
    };
    // One totals and stuck-condition query plus the eight unfiltered readiness reads.
    const COLD_READS: usize = 9;
    let (undeclared, hit, store) = inventory();
    assert!(!hit);
    assert_eq!(store, COLD_READS);
    assert!(std::str::from_utf8(&undeclared)
        .unwrap()
        .contains("\"condition_stuck\":0"));
    assert_eq!(inventory(), (undeclared, true, 0));

    sink(
        &kernel,
        condition,
        &[(
            "content",
            r#"
        @prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
        [] a ledger:Condition ; ledger:requires [
            <http://www.w3.org/2000/01/rdf-schema#label> "child work" ;
            ledger:partyLink ledger:parent
        ] .
    "#,
        )],
    );
    let (before, hit, store) = inventory();
    assert!(!hit);
    assert_eq!(store, COLD_READS);
    assert!(std::str::from_utf8(&before)
        .unwrap()
        .contains("\"condition_stuck\":1"));
    let (ready, _, _) = read(&kernel, next, &[]);
    assert!(inventory().1);
    assert_eq!(read(&kernel, next, &[]), (ready, true, 0));

    sink(
        &kernel,
        "urn:iki:ledger:beta:comment",
        &[("item", "1"), ("content", "Elsewhere")],
    );
    assert_eq!(inventory(), (before.clone(), true, 0));
    // next has no ready condition and keeps its existing write dependencies.
    read(&kernel, next, &[]);
    assert!(read(&kernel, next, &[]).1);

    sink(
        &kernel,
        "urn:iki:ledger:alpha:append",
        &[("content", "Party")],
    );
    sink(
        &kernel,
        "urn:iki:ledger:alpha:link",
        &[("item", "2"), ("content", "1"), ("type", "parent")],
    );
    let (after, hit, store) = inventory();
    assert!(!hit);
    assert_eq!(store, COLD_READS);
    assert_ne!(after, before);
    assert!(std::str::from_utf8(&after)
        .unwrap()
        .contains("\"condition_stuck\":0"));
    assert!(!read(&kernel, next, &[]).1);

    delete(&kernel, condition, &[]);
    assert_eq!(inventory(), (after.clone(), false, COLD_READS));
    assert_eq!(inventory(), (after, true, 0));
}

/// The reads that say when they were checked, so each recomputation shows in the answer.
fn dated_reads(ledger: &str) -> Vec<(String, Vec<(&'static str, &'static str)>)> {
    let json = vec![("as", "application/json")];
    vec![
        (format!("urn:iki:ledger:{ledger}:doctor"), vec![]),
        (format!("urn:iki:ledger:{ledger}:doctor"), json.clone()),
        (format!("urn:iki:ledger:{ledger}:stalled"), json.clone()),
        (format!("urn:iki:ledger:{ledger}:wait:item:1"), json),
    ]
}

/// ★ Ledger #1552. The doctor, the stalled list and an item's waiting line say when they were
/// checked. On 0.28.4 a write to any ledger recomputed them, so whoever could read one ledger's
/// doctor saw its time move when another ledger was written.
#[test]
fn a_write_to_another_ledger_does_not_move_the_time_an_answer_was_checked() {
    let kernel = two_ledgers();
    let before: Vec<_> = dated_reads("alpha")
        .iter()
        .map(|(iri, args)| read(&kernel, iri, args).0)
        .collect();
    for (verb, args) in [
        ("append", vec![("content", "Another item")]),
        ("comment", vec![("item", "1"), ("content", "elsewhere")]),
        ("label", vec![("item", "1"), ("content", "elsewhere")]),
        (
            "claim",
            vec![("item", "1"), ("content", "worker-1"), ("lease", "10m")],
        ),
    ] {
        sink(&kernel, &format!("urn:iki:ledger:beta:{verb}"), &args);
        for ((iri, args), bytes) in dated_reads("alpha").iter().zip(&before) {
            let (after, _, store) = read(&kernel, iri, args);
            assert_eq!(
                String::from_utf8_lossy(&after),
                String::from_utf8_lossy(bytes),
                "{iri} {args:?} moved ({store} store sub-requests) after a {verb} in beta"
            );
        }
    }
}

/// The other half: a write to the ledger itself is seen at once, its own claim included.
#[test]
fn a_write_to_the_ledger_itself_is_checked_again() {
    let kernel = two_ledgers();
    for (iri, args) in dated_reads("alpha") {
        let (before, _, _) = read(&kernel, &iri, &args);
        sink(
            &kernel,
            "urn:iki:ledger:alpha:comment",
            &[("item", "1"), ("content", "here")],
        );
        let (after, hit, _) = read(&kernel, &iri, &args);
        assert!(!hit, "{iri} {args:?} was served from before the write");
        assert_ne!(after, before, "{iri} {args:?} kept the old time");
    }
}

#[test]
fn an_empty_unmet_count_reads_only_the_probe_until_a_declaration_lands() {
    let kernel = two_ledgers();
    let args = [("condition", "unmet")];
    let count = || read(&kernel, "urn:iki:ledger:alpha:count", &args);
    assert_eq!(count(), (b"0\n".to_vec(), false, 1));
    assert_eq!(count(), (b"0\n".to_vec(), true, 0));
    sink(
        &kernel,
        "urn:iki:ledger:alpha:item:1:condition",
        &[("content", CHILD_CONDITION)],
    );
    assert_eq!(count(), (b"1\n".to_vec(), false, 2));
    assert_eq!(count(), (b"1\n".to_vec(), true, 0));
}
