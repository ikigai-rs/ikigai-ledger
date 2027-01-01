//! Ledger #5468. Measure each face from a fresh kernel so even identical store
//! queries from a previous face cannot warm its cache.
mod common;

use common::*;
use ikigai_core::{
    ArgRef, Capability, Clock, Endpoint, EndpointSpace, Fallback, Invocation, Iri, Kernel,
    Representation, Request, Resolution, Scope, Space, Time, TraceEvent, Tracer, Verb,
};
use ikigai_store::DurableStore;
use std::sync::{Arc, Mutex};

// Keep offers and claims live throughout setup and all reads, while exercising
// the ordinary (unpinned) cache path.
struct FixtureClock;
impl Clock for FixtureClock {
    fn now(&self) -> Time {
        Time::from_millis(1_789_430_400_000)
    }
}

fn host(store: DurableStore) -> Kernel {
    Kernel::new(Arc::new(Fallback::new(vec![
        Arc::new(RowStore(ikigai_store::space(store))),
        Arc::new(ikigai_ledger::space()),
    ])))
    .with_clock(Arc::new(FixtureClock))
}

const CONDITION: &str = r#"
    @prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
    [] a ledger:Condition ; ledger:requires [
        <http://www.w3.org/2000/01/rdf-schema#label> "release check" ;
        ledger:partyPrincipal <urn:job:release>
    ] .
"#;

fn fixture(copies: usize) -> DurableStore {
    let store = DurableStore::in_memory().unwrap();
    let kernel = kernel_over(store.clone()).with_clock(Arc::new(FixtureClock));
    let ledger = "alpha";
    let waiter = Capability::scoped([
        format!("urn:cap:ledger:claim:{ledger}"),
        format!("urn:cap:ledger:read:{ledger}"),
        graph_read(ledger),
        graph_write(ledger),
    ])
    .with_principal("urn:worker:waiting")
    .unwrap();
    let at = |resource: &str| format!("urn:iki:ledger:{ledger}:{resource}");
    let write = |resource: &str, args: &[(&str, &str)]| sink(&kernel, &at(resource), args);
    for copy in 0..copies {
        let id = |n: usize| (copy * 8 + n).to_string();
        for (i, state) in [
            "filed",
            "queued",
            "reviewed",
            "resolving",
            "refining",
            "shipping",
            "filed",
            "filed",
        ]
        .iter()
        .enumerate()
        {
            write("append", &[("content", &format!("Step {}", id(i + 1)))]);
            if *state != "filed" {
                write(
                    &format!("item:{}:state", id(i + 1)),
                    &[("from", "filed"), ("to", state)],
                );
            }
        }
        write(
            "comment",
            &[("item", &id(1)), ("content", "Check the release")],
        );
        write(
            "link",
            &[("item", &id(1)), ("content", &id(2)), ("type", "blocks")],
        );
        for when in ["ready", "close"] {
            write(
                &format!("item:{}:condition", id(1)),
                &[("when", when), ("content", CONDITION)],
            );
        }
        write("defer", &[("item", &id(3))]);
        write(
            "claim",
            &[("item", &id(4)), ("content", "working"), ("lease", "30m")],
        );
        write("close", &[("item", &id(8))]);
        write(
            "claim",
            &[("item", &id(7)), ("content", "first"), ("lease", "30m")],
        );
        try_as(
            &kernel,
            &waiter,
            Verb::Sink,
            &at(&format!("wait:item:{}", id(7))),
            &[("content", "waiting")],
        )
        .unwrap();
        delete(
            &kernel,
            &at("claim"),
            &[("item", &id(7)), ("from", "first")],
        );
    }

    // Populate the other four graphs in bulk from the real ledger writes.
    let triples = source(
        &kernel,
        "urn:iki:store:graph-construct",
        &[
            ("graph", "urn:iki:ledger:graph:alpha"),
            ("query", "CONSTRUCT WHERE { ?s ?p ?o }"),
        ],
    );
    for name in ["beta", "gamma", "delta", "epsilon"] {
        let graph = format!("urn:iki:ledger:graph:{name}");
        let data = triples.replace("urn:iki:ledger:alpha:", &format!("urn:iki:ledger:{name}:"));
        sink(
            &kernel,
            "urn:iki:store:graph-update",
            &[
                ("graph", &graph),
                (
                    "content",
                    &format!("INSERT DATA {{ GRAPH <{graph}> {{ {data} }} }}"),
                ),
            ],
        );
    }
    store
}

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

fn read(kernel: &Kernel, resource: &str, face: Face) -> Cost {
    let trace = Arc::new(Trace::default());
    let iri = Iri::parse(format!("urn:iki:ledger:{resource}")).unwrap();
    let mut request = Request::new(Verb::Source, iri);
    if matches!(face, Json) {
        request = request.with_arg("as", ArgRef::Inline(b"application/json".to_vec()));
    }
    futures::executor::block_on(kernel.issue_traced(request, &Capability::root(), trace.clone()))
        .unwrap();
    let cost = *trace.0.lock().unwrap();
    cost
}

#[derive(Clone, Copy, Debug)]
enum Face {
    Plain,
    Json,
}
use Face::*;

type Cost = (usize, usize); // Store requests, SELECT rows produced.
type Cases = [Cost; 3];

// Both ledgers and next issue more requests as the number of items grows.
// The other reads keep their request counts, even when they return more rows.
// Inventory includes beta, so its write invalidates the listing. Item and
// history hang on alpha's graph thread (ledger #5458), so a beta write leaves
// them cached.
#[rustfmt::skip]
const COSTS: &[(&str, Face, Cases, Cases)] = &[
    //                             8 items per ledger              32 items per ledger
    //                             cold     repeat  beta write     cold       repeat  beta write
    ("ledgers",              Plain, [(81,70),  (0,0), (81,14)],     [(156,235), (0,0), (156,47)]),
    ("ledgers",              Json,  [(81,70),  (0,0), (81,14)],     [(156,235), (0,0), (156,47)]),
    ("alpha:next",           Plain, [(15,15), (0,0), (0,0)],       [(30,55),   (0,0), (0,0)]),
    ("alpha:next",           Json,  [(22,16), (0,0), (0,0)],       [(37,64),   (0,0), (0,0)]),
    ("alpha:items",          Plain, [(4,8),   (0,0), (0,0)],       [(4,32),    (0,0), (0,0)]),
    ("alpha:items",          Json,  [(10,11), (0,0), (0,0)],       [(10,44),   (0,0), (0,0)]),
    ("alpha:count",          Plain, [(1,1),   (0,0), (0,0)],       [(1,1),     (0,0), (0,0)]),
    ("alpha:count",          Json,  [(1,1),   (0,0), (0,0)],       [(1,1),     (0,0), (0,0)]),
    ("alpha:item:1",         Plain, [(17,10), (0,0), (0,0)],       [(17,10),   (0,0), (0,0)]),
    ("alpha:item:1",         Json,  [(19,12), (0,0), (0,0)],       [(19,12),   (0,0), (0,0)]),
    ("alpha:item:1:history", Plain, [(5,23),  (0,0), (0,0)],       [(5,23),    (0,0), (0,0)]),
    ("alpha:item:1:history", Json,  [(5,23),  (0,0), (0,0)],       [(5,23),    (0,0), (0,0)]),
    ("alpha:doctor",         Plain, [(15,4),  (0,0), (0,0)],       [(15,13),   (0,0), (0,0)]),
    ("alpha:doctor",         Json,  [(15,4),  (0,0), (0,0)],       [(15,13),   (0,0), (0,0)]),
];

#[test]
fn main_read_costs() {
    for copies in [1, 4] {
        let store = fixture(copies);
        for &(resource, face, small, large) in COSTS {
            let kernel = host(store.clone());
            let [cold, repeat, after] = if copies == 1 { small } else { large };
            let check = |case: &str, expected: Cost| {
                let actual = read(&kernel, resource, face);
                for (unit, old, new) in [
                    ("store requests", expected.0, actual.0),
                    ("SELECT rows", expected.1, actual.1),
                ] {
                    assert!(old == new,
                        "{resource} {face:?}, {case}, {} items per ledger: {unit} changed from {old} to {new}. \
                         If this is intended, change the table, and give the read's time before and after in the pull request and the CHANGELOG.",
                        copies * 8);
                }
            };
            check("cold", cold);
            check("second read", repeat);
            sink(
                &kernel,
                "urn:iki:ledger:beta:comment",
                &[("item", "1"), ("content", "Elsewhere")],
            );
            check("after a write to beta", after);
        }
    }
}
