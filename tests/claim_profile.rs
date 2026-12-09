//! Uncontended claim cost over RocksDB (ledger #4819). Run in release mode:
//!
//! ```text
//! cargo test --release --test claim_profile -- --ignored --nocapture
//! ```
//!
//! Set `CLAIM_PROFILE_SPARQL=1` to print the measured claim's SPARQL. See
//! `docs/claim-profile.md` for the workload and how to interpret the split timings.

mod common;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use common::*;
use ikigai_core::{
    CachePolicy, Capability, Description, Endpoint, EntryFacts, Fallback, Invocation, Kernel,
    Representation, Request, Resolution, Result, Scope, Space, Verb,
};
use ikigai_store::{DurableStore, TimeBudget};
use oxigraph::model::Quad;

const GRAPH: &str = "urn:iki:ledger:graph:default";
const UPDATE: &str = "urn:iki:store:graph-update";

struct NoCache;

impl CachePolicy for NoCache {
    fn admit(&self, _: &EntryFacts<'_>) -> bool {
        false
    }

    fn victim(&self, _: &[EntryFacts<'_>]) -> Option<usize> {
        None
    }
}

#[derive(Default)]
struct Samples(Mutex<Option<Vec<Call>>>);

struct Call {
    door: &'static str,
    sparql: String,
    elapsed: Duration,
}

struct Timed<T>(T, Arc<Samples>);

impl Space for Timed<Arc<dyn Space>> {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        self.0.resolve(request, scope).map_endpoint(|endpoint| {
            Arc::new(Timed(endpoint, Arc::clone(&self.1))) as Arc<dyn Endpoint>
        })
    }
}

#[async_trait]
impl Endpoint for Timed<Arc<dyn Endpoint>> {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let (door, argument) = match inv.request.target.as_str() {
            "urn:iki:store:graph-select" => ("graph-select", "query"),
            "urn:iki:store:graph-ask" => ("graph-ask", "query"),
            UPDATE => ("graph-update", "content"),
            _ => return self.0.invoke(inv).await,
        };
        if self.1 .0.lock().unwrap().is_none() {
            return self.0.invoke(inv).await;
        }
        let sparql = inv.inline_str(argument)?.to_owned();
        let started = Instant::now();
        let result = self.0.invoke(inv).await;
        let elapsed = started.elapsed();
        if let Some(calls) = self.1 .0.lock().unwrap().as_mut() {
            calls.push(Call {
                door,
                sparql,
                elapsed,
            });
        }
        result
    }

    fn name(&self) -> &str {
        self.0.name()
    }

    fn describe(&self) -> Description {
        self.0.describe()
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = PathBuf::from("target").join(format!(
            "claim-profile-{}-{}",
            std::process::id(),
            nonce.as_nanos(),
        ));
        std::fs::create_dir_all("target").expect("create benchmark parent");
        std::fs::create_dir(&path).expect("create fresh benchmark directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn snapshot(store: &DurableStore) -> HashSet<Quad> {
    store.snapshot_iter().map(|quad| quad.unwrap()).collect()
}

/// Reverse just the measured claim, outside the timers, so the exact same statements
/// can run again on the same data. Appends and the measured claim use only this graph.
fn restore(kernel: &Kernel, before: &HashSet<Quad>, after: &HashSet<Quad>) {
    let mut updates = Vec::new();
    for (verb, quads) in [
        ("DELETE", after.difference(before)),
        ("INSERT", before.difference(after)),
    ] {
        let mut triples = String::new();
        for quad in quads {
            assert_eq!(quad.graph_name.to_string(), format!("<{GRAPH}>"));
            use std::fmt::Write;
            writeln!(
                triples,
                "{} {} {} .",
                quad.subject, quad.predicate, quad.object
            )
            .unwrap();
        }
        if !triples.is_empty() {
            updates.push(format!("{verb} DATA {{ GRAPH <{GRAPH}> {{ {triples} }} }}"));
        }
    }
    sink(
        kernel,
        UPDATE,
        &[("graph", GRAPH), ("content", &updates.join(" ;\n"))],
    );
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn timed(run: impl FnOnce() -> String) -> f64 {
    let start = Instant::now();
    let answer = run();
    let elapsed = start.elapsed();
    assert!(!answer.is_empty());
    ms(elapsed)
}

fn profile(items: usize, split: bool) {
    let dir = Scratch::new();
    // Do not let a slow sample turn into a timeout on a slower machine.
    let store = DurableStore::open(&dir.0)
        .unwrap()
        .with_time_budget(TimeBudget::new(Duration::from_secs(30)));
    let samples = Arc::new(Samples::default());
    let space = Fallback::new(vec![
        Arc::new(Timed(
            Arc::new(ikigai_store::space(store.clone())) as Arc<dyn Space>,
            Arc::clone(&samples),
        )) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default()))
            .with_cache_policy(Arc::new(NoCache));

    for n in 1..=items {
        assert_eq!(
            append(&kernel, &format!("Work item {n}\n\nA short body."), &[]),
            format!("#{n}")
        );
    }

    // A worker, not a dispatcher or root: the normal claim must carry the offer guard.
    let worker = Capability::scoped([
        "urn:cap:ledger:claim:default".to_owned(),
        "urn:cap:ledger:read:default".to_owned(),
        graph_read("default"),
        graph_write("default"),
    ])
    .with_principal("urn:claim-profile:worker")
    .unwrap();
    let claim_item = |item| {
        try_as(
            &kernel,
            &worker,
            Verb::Sink,
            "urn:iki:ledger:claim",
            &[
                ("item", item),
                ("content", "profile-worker"),
                ("lease", "30m"),
            ],
        )
        .unwrap()
    };
    *samples.0.lock().unwrap() = Some(Vec::new());
    let claim = timed(|| claim_item("1"));
    let calls = samples.0.lock().unwrap().take().unwrap();
    let batch = calls
        .iter()
        .find(|call| call.door == "graph-update")
        .unwrap();
    assert_eq!(calls.iter().filter(|c| c.door == "graph-update").count(), 1);

    let label = timed(|| {
        sink(
            &kernel,
            "urn:iki:ledger:label",
            &[("item", "2"), ("content", "profile")],
        )
    });
    let comment = timed(|| {
        sink(
            &kernel,
            "urn:iki:ledger:comment",
            &[("item", "3"), ("content", "A profile comment")],
        )
    });
    let close = timed(|| sink(&kernel, "urn:iki:ledger:close", &[("item", "4")]));

    println!(
        "{items} items (milliseconds)\nClaim {claim:.3}\nLabel {label:.3}\nComment {comment:.3}\nClose {close:.3}"
    );
    let show_sparql = std::env::var_os("CLAIM_PROFILE_SPARQL").is_some();
    for (i, call) in calls.iter().enumerate() {
        println!(
            "Claim store call {} ({}) {:.3} ms",
            i + 1,
            call.door,
            ms(call.elapsed)
        );
        if show_sparql {
            println!("{}", call.sparql);
        }
    }
    if split {
        // Capture a second claim on a fresh item so diagnostic snapshots do not warm
        // the first claim's data. Restore before replaying the statements in order.
        let before = snapshot(&store);
        *samples.0.lock().unwrap() = Some(Vec::new());
        claim_item("5");
        let captured = samples.0.lock().unwrap().take().unwrap();
        let batch = captured
            .iter()
            .find(|call| call.door == "graph-update")
            .unwrap();
        let after = snapshot(&store);
        restore(&kernel, &before, &after);

        // The ledger's batch() emits this delimiter. These fixture literals never contain it.
        // Split ONLY in the scratch benchmark. Putting this on the claim path would break atomicity.
        for (i, operation) in batch.sparql.split(" ;\n").enumerate() {
            let elapsed = timed(|| {
                try_as(
                    &kernel,
                    &worker,
                    Verb::Sink,
                    UPDATE,
                    &[
                        ("graph", GRAPH),
                        ("content", &format!("# claim-profile split\n{operation}")),
                    ],
                )
                .unwrap()
            });
            println!("Claim update operation {} {:.3} ms", i + 1, elapsed);
            if show_sparql {
                println!("{operation}");
            }
        }
        assert!(
            snapshot(&store) == after,
            "split replay must reach the same RDF state"
        );
    }
    println!();
}

#[test]
#[ignore = "fills four persistent ledgers to measure wall time"]
fn claim_cost_by_item_count() {
    for items in [100, 1_000, 5_000, 10_000] {
        profile(items, items == 100 || items == 10_000);
    }
}
