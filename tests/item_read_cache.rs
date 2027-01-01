//! Ledger #5458 (build item 3 of `docs/design/checkpoints.md`): the item read and the history
//! read hang on their ledger's own graph thread, not on `urn:iki:store:graph-update`, which
//! every scoped write to ANY graph cuts. A write to another ledger leaves both cached; a
//! write to this ledger cuts each. The JSON item read also looks up the number of an item it
//! links to in another ledger, so a write to THAT ledger still recomputes it.
//!
//! The design's third read, a cached resume answer, waits for build item 2: resume is not on
//! main, so its part of this test is left out until it lands.
//!
//! Each read goes through `Kernel::issue_traced`, so a hit is a hit: one trace event, marked
//! `cache_hit`, and no store sub-request. Equal bytes alone could not tell a hit from a
//! recomputation.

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

/// Every face of the item read and the history read of `{ledger}`'s item 1.
fn reads(ledger: &str) -> Vec<(String, Vec<(&'static str, &'static str)>)> {
    let item = format!("urn:iki:ledger:{ledger}:item:1");
    let history = format!("urn:iki:ledger:{ledger}:item:1:history");
    vec![
        (item.clone(), vec![]),
        (item.clone(), vec![("as", "application/json")]),
        (item, vec![("as", "text/turtle")]),
        (history.clone(), vec![]),
        (history, vec![("as", "application/json")]),
    ]
}

/// The bytes, whether the read was a cache hit, and how many store sub-requests it issued.
fn read(kernel: &ikigai_core::Kernel, iri: &str, args: &[(&str, &str)]) -> (Vec<u8>, bool, usize) {
    let trace = Arc::new(Trace::default());
    let mut request = Request::new(Verb::Source, Iri::parse(iri).unwrap());
    for (name, value) in args {
        request = request.with_arg(
            *name,
            ikigai_core::ArgRef::Inline(value.as_bytes().to_vec()),
        );
    }
    let repr = futures::executor::block_on(kernel.issue_traced(
        request,
        &Capability::root(),
        trace.clone(),
    ))
    .unwrap_or_else(|e| panic!("{iri} {args:?}: {e}"));
    let events = trace.0.lock().unwrap();
    let hit = events.len() == 1 && events[0].cache_hit;
    (repr.bytes, hit, events.len().saturating_sub(1))
}

/// Two ledgers, each with item 1 and one comment on it.
fn two_ledgers() -> ikigai_core::Kernel {
    let kernel = kernel();
    for ledger in ["alpha", "beta"] {
        sink(
            &kernel,
            &format!("urn:iki:ledger:{ledger}:append"),
            &[("content", "Cache me")],
        );
        sink(
            &kernel,
            &format!("urn:iki:ledger:{ledger}:comment"),
            &[("item", "1"), ("content", "a first comment")],
        );
    }
    kernel
}

/// The bytes of every read, after checking each is served from the cache on a second read.
fn warm(kernel: &ikigai_core::Kernel, ledger: &str) -> Vec<Vec<u8>> {
    let before: Vec<_> = reads(ledger)
        .iter()
        .map(|(iri, args)| read(kernel, iri, args).0)
        .collect();
    for (iri, args) in reads(ledger) {
        let (_, hit, store) = read(kernel, &iri, &args);
        assert!(
            hit,
            "{iri} {args:?} must be cached before the write ({store} store sub-requests)"
        );
    }
    before
}

#[test]
fn a_write_to_another_ledger_leaves_the_item_and_history_reads_cached() {
    let kernel = two_ledgers();
    let before = warm(&kernel, "alpha");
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
fn a_write_to_the_ledger_itself_cuts_the_item_and_history_reads() {
    let kernel = two_ledgers();
    let before = warm(&kernel, "alpha");
    // A claim changes both: the item's holder and a `claim` event in its history.
    sink(
        &kernel,
        "urn:iki:ledger:alpha:claim",
        &[("item", "1"), ("content", "worker-1"), ("lease", "10m")],
    );
    for ((iri, args), bytes) in reads("alpha").into_iter().zip(before) {
        let (after, hit, _) = read(&kernel, &iri, &args);
        assert!(!hit, "{iri} {args:?} must recompute after a write to alpha");
        assert_ne!(after, bytes, "{iri} {args:?} served the pre-write answer");
    }
}

#[test]
fn a_linked_ledger_still_recomputes_the_json_item_read() {
    let kernel = two_ledgers();
    sink(
        &kernel,
        "urn:iki:ledger:gamma:append",
        &[("content", "Nothing links here")],
    );
    let far = source(
        &kernel,
        "urn:iki:ledger:beta:item:1",
        &[("as", "application/json")],
    );
    let far: serde_json::Value = serde_json::from_str(&far).unwrap();
    sink(
        &kernel,
        "urn:iki:ledger:alpha:link",
        &[
            ("item", "1"),
            ("content", far["item"]["iri"].as_str().unwrap()),
            ("type", "related"),
        ],
    );
    let item = "urn:iki:ledger:alpha:item:1";
    let json = [("as", "application/json")];
    let target = |bytes: &[u8]| {
        let doc: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        doc["item"]["links"][0]["target"].clone()
    };
    let before = warm(&kernel, "alpha");
    assert_eq!(target(&before[1])["display"], "beta#1");

    // A ledger it does not link to: still cached.
    sink(
        &kernel,
        "urn:iki:ledger:gamma:comment",
        &[("item", "1"), ("content", "noise elsewhere")],
    );
    assert!(read(&kernel, item, &json).1);

    // The ledger it links to: recomputed, and the other reads are not.
    delete(&kernel, "urn:iki:ledger:beta:item:1", &[]);
    for (at, (iri, args)) in reads("alpha").into_iter().enumerate() {
        let (after, hit, _) = read(&kernel, &iri, &args);
        if at == 1 {
            assert!(
                !hit,
                "the linked item is gone, so its number must be read again"
            );
            assert!(target(&after)["number"].is_null(), "{}", target(&after));
        } else {
            assert!(hit, "{iri} {args:?} reads only alpha");
            assert_eq!(after, before[at]);
        }
    }
}

#[test]
fn exists_stays_cached_across_ledgers_and_a_broad_update_cuts_it() {
    let kernel = two_ledgers();
    let exists = |expected: &str| {
        let trace = Arc::new(Trace::default());
        let repr = futures::executor::block_on(kernel.issue_traced(
            Request::new(
                Verb::Exists,
                Iri::parse("urn:iki:ledger:alpha:item:1").unwrap(),
            ),
            &Capability::root(),
            trace.clone(),
        ))
        .unwrap();
        assert_eq!(repr.bytes, expected.as_bytes());
        let events = trace.0.lock().unwrap();
        events.len() == 1 && events[0].cache_hit
    };
    exists("true\n");
    assert!(exists("true\n"));
    sink(
        &kernel,
        "urn:iki:ledger:beta:comment",
        &[("item", "1"), ("content", "noise elsewhere")],
    );
    assert!(exists("true\n"), "a write to beta must leave it cached");
    sink(&kernel, "urn:iki:store:update", &[("content", "CLEAR ALL")]);
    assert!(!exists("false\n"), "a broad update must cut it");
}
