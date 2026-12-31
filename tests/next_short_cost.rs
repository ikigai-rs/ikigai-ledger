//! Ledger #5114: what `next limit=1 excluded=none` reads as low-priority items are added, on
//! the short path and on the whole read (`test_hooks::NO_SHORT_NEXT`), in the style of
//! `tests/read_cost.rs`: store requests and SELECT rows.
//!
//! The short path reads the most urgent priority's open items and loads only the first ready
//! one, so items added at a lower priority cost it one row (their priority among the distinct
//! ones) and no request; the whole read reads every one.
mod common;

use common::*;
use ikigai_core::{
    ArgRef, Capability, Endpoint, EndpointSpace, Fallback, Invocation, Iri, Kernel, Representation,
    Request, Resolution, Scope, Space, TraceEvent, Tracer, Verb,
};
use ikigai_ledger::select::test_hooks as hooks;
use ikigai_store::DurableStore;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

// The store returns SELECT solutions as SPARQL JSON. Attach the number
// produced to each executed query. A cache hit issues a request but produces
// no new solutions.
struct RowStore(EndpointSpace);
struct RowEndpoint(Arc<dyn Endpoint>);
impl Space for RowStore {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        self.0
            .resolve(request, scope)
            .map_endpoint(|inner| Arc::new(RowEndpoint(inner)) as _)
    }
}
#[async_trait::async_trait]
impl Endpoint for RowEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> ikigai_core::Result<Representation> {
        let answer = self.0.invoke(inv).await?;
        if matches!(
            inv.request.target.as_str(),
            "urn:iki:store:graph-select" | "urn:iki:store:select"
        ) {
            let json: serde_json::Value = serde_json::from_slice(&answer.bytes).unwrap();
            let rows = json["results"]["bindings"].as_array().unwrap().len();
            inv.trace_note("rows", rows.to_string());
        }
        Ok(answer)
    }
    fn name(&self) -> &str {
        self.0.name()
    }
    fn describe(&self) -> ikigai_core::Description {
        self.0.describe()
    }
}

#[derive(Default)]
struct Trace(Mutex<Cost>);
impl Tracer for Trace {
    fn record(&self, event: TraceEvent) {
        if event.target.starts_with("urn:iki:store:") {
            let mut cost = self.0.lock().unwrap();
            cost.0 += 1;
            for (key, value) in event.notes {
                if key == "rows" {
                    cost.1 += value.parse::<usize>().unwrap();
                }
            }
        }
    }
}

type Cost = (usize, usize); // Store requests, SELECT rows produced.

fn host(store: DurableStore) -> Kernel {
    Kernel::new(Arc::new(Fallback::new(vec![
        Arc::new(RowStore(ikigai_store::space(store))),
        Arc::new(ikigai_ledger::space()),
    ])))
    .with_clock(Arc::new(TickingClock::default()))
}

/// `next limit=1 excluded=none` from a kernel that has answered nothing, so no answer is warm.
fn read(kernel: &Kernel, whole: bool) -> Cost {
    let trace = Arc::new(Trace::default());
    let request = Request::new(
        Verb::Source,
        Iri::parse("urn:iki:ledger:alpha:next").unwrap(),
    )
    .with_arg("limit", ArgRef::Inline(b"1".to_vec()))
    .with_arg("excluded", ArgRef::Inline(b"none".to_vec()));
    hooks::NO_SHORT_NEXT.store(whole, Ordering::SeqCst);
    let answer = futures::executor::block_on(kernel.issue_traced(
        request,
        &Capability::root(),
        trace.clone(),
    ));
    hooks::NO_SHORT_NEXT.store(false, Ordering::SeqCst);
    answer.unwrap();
    let cost = *trace.0.lock().unwrap();
    cost
}

#[test]
fn many_low_priority_items_add_nothing_to_limit_1() {
    let store = DurableStore::in_memory().unwrap();
    let kernel = kernel_over(store.clone());
    // Every space over the dataset is bound before the first read.
    let fresh: Vec<Kernel> = (0..4).map(|_| host(store.clone())).collect();
    let at = |what: &str| format!("urn:iki:ledger:alpha:{what}");
    sink(
        &kernel,
        &at("append"),
        &[("content", "urgent"), ("priority", "0")],
    );
    sink(
        &kernel,
        &at("append"),
        &[("content", "held"), ("priority", "0")],
    );
    sink(&kernel, &at("defer"), &[("item", "2")]);
    let (short_before, whole_before) = (read(&fresh[0], false), read(&fresh[1], true));
    let added = 40;
    for _ in 0..added {
        sink(
            &kernel,
            &at("append"),
            &[("content", "later"), ("priority", "4")],
        );
    }
    let (short_after, whole_after) = (read(&fresh[2], false), read(&fresh[3], true));
    println!("short {short_before:?} → {short_after:?}; whole {whole_before:?} → {whole_after:?}");
    // One row more: the new priority among the distinct priorities the walk starts from.
    assert_eq!(
        short_after.0, short_before.0,
        "the short path asks more of the store"
    );
    assert_eq!(
        short_after.1,
        short_before.1 + 1,
        "the short path reads the items it never ranks"
    );
    assert!(
        whole_after.1 >= whole_before.1 + added,
        "the whole read reads every added item: {whole_before:?} → {whole_after:?}"
    );
}
