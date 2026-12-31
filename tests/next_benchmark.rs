//! Manual measurements: `cargo test --release --test next_benchmark -- --ignored --nocapture`.
//! Three cold calls per size and load condition over a durable store. A graph write before
//! each call invalidates the store cache; loaded runs use four CPU-bound threads per available
//! core. The store ceiling is five seconds, including for root. The breakdown times scoped
//! SELECTs; the remainder includes decoding, readiness, ranking and rendering. Join ablations
//! use the original query at 20,000 items; their differences are not additive. A warm
//! read follows the first successful cold call without an intervening write.
mod common;
use common::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Instant;
const G: &str = "urn:iki:ledger:graph:default";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
fn item(k: usize) -> String {
    format!("urn:iki:ledger:default:item:bulk{k:06}0000000000000")
}
fn bulk(kernel: &ikigai_core::Kernel, n: usize) {
    bulk_in(kernel, n, "default");
}

fn bulk_in(kernel: &ikigai_core::Kernel, n: usize, ledger: &str) {
    let graph = format!("urn:iki:ledger:graph:{ledger}");
    let item = |k| item(k).replace(":default:", &format!(":{ledger}:"));
    for start in (1..=n).step_by(400) {
        let mut data = String::new();
        for k in start..=(start + 399).min(n) {
            let status = if k % 4 == 0 { "closed" } else { "open" };
            data.push_str(&format!("<{}> a <{NS}Item>; <{NS}number> {k}; <http://purl.org/dc/terms/title> \"step {k}\"; <{NS}status> <{NS}{status}>; <{NS}priority> {}; <http://purl.org/dc/terms/created> \"2026-09-15T00:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime>; <http://purl.org/dc/terms/modified> \"2026-09-15T00:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime>.\n", item(k), k%5));
            if k % 3 == 0 {
                data.push_str(&format!("<{}> <{NS}label> \"rust\".\n", item(k)));
            }
            if k % 7 == 0 && k < n {
                data.push_str(&format!("<{}> <{NS}blocks> <{}>.\n", item(k), item(k + 1)));
            }
            if k % 13 == 0 {
                data.push_str(&format!("<urn:bench:mirror:{k}> a <{NS}Mirror>; <{NS}linkType> <{NS}blocks>; <{NS}onItem> <{}>; <{NS}mirrorOf> <urn:iki:ledger:other:item:{k}>; <{NS}subjectOpen> true; <{NS}linkPresent> true.\n", item(k)));
            }
            if k % 11 == 0 {
                let expiry = if k % 22 == 0 {
                    "2026-08-01T00:00:00Z"
                } else {
                    "2026-10-01T00:00:00Z"
                };
                data.push_str(&format!("<{}> <{NS}claimedBy> \"worker\"; <{NS}leaseExpires> \"{expiry}\"^^<http://www.w3.org/2001/XMLSchema#dateTime>.\n", item(k)));
            }
            if k % 17 == 0 {
                data.push_str(&format!(
                    "<{}> <{NS}blocks> <urn:iki:ledger:other:item:{k}>.\n",
                    item(k)
                ));
            }
            if k % 19 == 0 {
                data.push_str(&format!("<{}> <{NS}deferred> true.\n", item(k)));
            }
        }
        sink(
            kernel,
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
}
// Load the same graph on both revisions. One in ten filed items wait for a job.
fn bulk_ready_conditions(kernel: &ikigai_core::Kernel, n: usize) {
    for chunk in (1..=n)
        .filter(|k| k % 4 != 0 && k % 10 == 1)
        .collect::<Vec<_>>()
        .chunks(400)
    {
        let mut data = String::new();
        for &k in chunk {
            let item = item(k);
            let condition = format!("{item}:condition:ready:bench");
            let req = format!("{condition}:requirement:1");
            data.push_str(&format!(
                "<{item}> <{NS}readyWhen> <{condition}> . \
                 <{condition}> a <{NS}Condition>; <{NS}onItem> <{item}>; <{NS}requires> <{req}> . \
                 <{req}> <{NS}partyPrincipal> <urn:bench:release-job>; \
                    <http://www.w3.org/2000/01/rdf-schema#label> \"release job ran\" . "
            ));
        }
        sink(
            kernel,
            "urn:iki:store:graph-update",
            &[
                ("graph", G),
                (
                    "content",
                    &format!("INSERT DATA {{ GRAPH <{G}> {{ {data} }} }}"),
                ),
            ],
        );
    }
}

#[test]
#[ignore]
fn measure_next_with_ready_conditions() {
    measure(true);
}

#[test]
#[ignore]
fn measure_next() {
    measure(false);
}

fn measure(conditions: bool) {
    for n in [1000, 5000, 20000] {
        let path = std::path::PathBuf::from(format!("target/next-bench-{conditions}-{n}"));
        let _ = std::fs::remove_dir_all(&path);
        let store = ikigai_store::DurableStore::open(&path).unwrap();
        let kernel = kernel_over(store.clone());
        bulk(&kernel, n);
        if conditions {
            bulk_ready_conditions(&kernel, n);
        }
        drop(kernel);
        let budget = ikigai_store::TimeBudget::new(std::time::Duration::from_secs(5))
            .with_ceiling(std::time::Duration::from_secs(5));
        let (kernel, metrics) = measured_kernel(store.with_time_budget(budget));
        for loaded in [false, true] {
            let stop = Arc::new(AtomicBool::new(false));
            let workers: Vec<_> = if loaded {
                (0..std::thread::available_parallelism().unwrap().get() * 4)
                    .map(|_| {
                        let stop = stop.clone();
                        std::thread::spawn(move || {
                            let mut x = 1u64;
                            while !stop.load(Ordering::Relaxed) {
                                x = std::hint::black_box(
                                    x.wrapping_mul(6364136223846793005).wrapping_add(1),
                                );
                            }
                            std::hint::black_box(x);
                        })
                    })
                    .collect()
            } else {
                vec![]
            };
            for run in 0..3 {
                // A graph write invalidates the store's query cache for this call.
                sink(&kernel, "urn:iki:store:graph-update", &[("graph", G), ("content", &format!("INSERT DATA {{ GRAPH <{G}> {{ <urn:bench:cache> <urn:bench:run> \"{loaded}-{run}\" }} }}"))]);
                std::thread::sleep(std::time::Duration::from_millis(300));
                metrics.lock().unwrap().clear();
                let start = Instant::now();
                let result = try_verb(
                    &kernel,
                    ikigai_core::Verb::Source,
                    "urn:iki:ledger:next",
                    &[],
                );
                let elapsed = start.elapsed();
                let counts = metrics.lock().unwrap();
                let breakdown = [
                    "readiness",
                    "multivalued",
                    "mirror",
                    "ready-condition",
                    "other",
                ]
                .map(|name| {
                    (
                        name,
                        counts
                            .iter()
                            .filter(|(kind, _)| *kind == name)
                            .map(|(_, time)| *time)
                            .sum::<std::time::Duration>(),
                    )
                });
                println!(
                    "{n} loaded={loaded} run={run}: {elapsed:?} {} {breakdown:?}",
                    result
                        .as_ref()
                        .map(|_| "ok".to_string())
                        .unwrap_or_else(|e| e.to_string())
                );
                drop(counts);
                if run == 0 && result.is_ok() {
                    metrics.lock().unwrap().clear();
                    let start = Instant::now();
                    let warm = try_verb(
                        &kernel,
                        ikigai_core::Verb::Source,
                        "urn:iki:ledger:next",
                        &[],
                    );
                    let elapsed = start.elapsed();
                    let selects = metrics.lock().unwrap().len();
                    println!(
                        "{n} loaded={loaded} warm: {elapsed:?} ok={} selects={selects}",
                        warm.is_ok()
                    );
                    assert!(warm.is_ok());
                    assert_eq!(selects, 0, "warm read should hit the endpoint cache");
                }
            }
            stop.store(true, Ordering::Relaxed);
            for worker in workers {
                worker.join().unwrap();
            }
        }
        drop(kernel);
        std::fs::remove_dir_all(path).unwrap();
    }
}

// Run the original readiness query through the real endpoint and compare the complete
// ranked plain answer, including exclusions and their reasons, with the new query.
struct ReferenceStore {
    inner: std::sync::Arc<dyn ikigai_core::Space>,
    reference: std::sync::Arc<AtomicBool>,
    hits: std::sync::Arc<Hits>,
}
struct ReferenceEndpoint {
    inner: std::sync::Arc<dyn ikigai_core::Endpoint>,
    reference: std::sync::Arc<AtomicBool>,
    hits: std::sync::Arc<Hits>,
}
/// The readiness reads one `next` issued, by how they were answered.
#[derive(Default)]
struct Hits {
    /// Answered by the original query over the whole ledger (the reference, unnarrowed).
    whole: std::sync::atomic::AtomicUsize,
    /// Answered by the original query over the read's own `VALUES` list (the reference,
    /// narrowed).
    listed: std::sync::atomic::AtomicUsize,
    /// Passed through to the store as the new code wrote them (the reference off).
    passed: std::sync::atomic::AtomicUsize,
}
impl Hits {
    /// `(whole, listed, passed)` since the last call, and zero again.
    fn take(&self) -> (usize, usize, usize) {
        (
            self.whole.swap(0, Ordering::Relaxed),
            self.listed.swap(0, Ordering::Relaxed),
            self.passed.swap(0, Ordering::Relaxed),
        )
    }
}
impl ikigai_core::Space for ReferenceStore {
    fn resolve(
        &self,
        request: &ikigai_core::Request,
        scope: &ikigai_core::Scope,
    ) -> ikigai_core::Resolution {
        let reference = self.reference.clone();
        let hits = self.hits.clone();
        self.inner
            .resolve(request, scope)
            .map_endpoint(move |inner| {
                std::sync::Arc::new(ReferenceEndpoint {
                    inner,
                    reference,
                    hits,
                }) as _
            })
    }
}
#[async_trait::async_trait]
impl ikigai_core::Endpoint for ReferenceEndpoint {
    async fn invoke(
        &self,
        inv: &ikigai_core::Invocation<'_>,
    ) -> ikigai_core::Result<ikigai_core::Representation> {
        let readiness = (inv.request.target.as_str() == "urn:iki:store:graph-select")
            .then(|| inv.inline_str("query").ok())
            .flatten()
            .filter(|query| query.contains("SELECT ?item ?number ?title ?status WHERE"));
        if let Some(query) = readiness {
            if !self.reference.load(Ordering::Relaxed) {
                self.hits.passed.fetch_add(1, Ordering::Relaxed);
                return self.inner.invoke(inv).await;
            }
            // A read of named items (a narrowed `next`) runs the original query over the same
            // names: the old answer, once per read. A read with no names runs it over the
            // whole ledger.
            let original = original_query();
            let original = match query.find("VALUES ?item {") {
                Some(at) => {
                    self.hits.listed.fetch_add(1, Ordering::Relaxed);
                    let end = query[at..].find('}').map_or(query.len(), |e| at + e + 1);
                    original.replacen(
                        &format!("GRAPH <{G}> {{ "),
                        &format!("GRAPH <{G}> {{ {} ", &query[at..end]),
                        1,
                    )
                }
                None => {
                    self.hits.whole.fetch_add(1, Ordering::Relaxed);
                    original
                }
            };
            let request = ikigai_core::Request::new(
                ikigai_core::Verb::Source,
                ikigai_core::Iri::parse("urn:iki:store:graph-select").unwrap(),
            )
            .with_arg("graph", ikigai_core::ArgRef::Inline(G.as_bytes().to_vec()))
            .with_arg("query", ikigai_core::ArgRef::Inline(original.into_bytes()));
            return inv.issue(request).await;
        }
        self.inner.invoke(inv).await
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn describe(&self) -> ikigai_core::Description {
        self.inner.describe()
    }
}
fn original_query() -> String {
    let rdf = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
    let dc = "http://purl.org/dc/terms/";
    let xsd = "http://www.w3.org/2001/XMLSchema#dateTime";
    format!("SELECT ?item ?kind ?number ?title ?status ?priority ?deferred ?holder ?created ?modified ?state ?expires ?awaiting WHERE {{ GRAPH <{G}> {{ ?item <{rdf}> <{NS}Item> ; <{NS}number> ?number ; <{dc}title> ?title ; <{NS}status> ?status . OPTIONAL {{ ?item <{dc}created> ?created }} OPTIONAL {{ ?item <{dc}modified> ?modified }} OPTIONAL {{ ?item <{rdf}> ?kind . FILTER(?kind != <{NS}Item>) }} OPTIONAL {{ ?item <{NS}priority> ?priority }} OPTIONAL {{ ?item <{NS}deferred> ?deferred }} OPTIONAL {{ ?item <{NS}claimedBy> ?holder }} OPTIONAL {{ ?item <{NS}state> ?state }} OPTIONAL {{ ?item <{NS}leaseExpires> ?expires }} OPTIONAL {{ ?item <{NS}awaiting> ?awaiting }} ?item <{NS}status> <{NS}open> . }} }} ORDER BY DESC(COALESCE(<{xsd}>(?modified), <{xsd}>(?created))) DESC(?number)")
}

#[test]
fn one_ready_query_checks_all_open_conditions() {
    let (kernel, metrics) = measured_kernel(ikigai_store::DurableStore::in_memory().unwrap());
    bulk(&kernel, 100);
    bulk_ready_conditions(&kernel, 100);
    let next = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(
        next.matches("waiting on its ready condition").count() > 5,
        "{next}"
    );
    assert_eq!(
        metrics
            .lock()
            .unwrap()
            .iter()
            .filter(|(kind, _)| *kind == "ready-condition")
            .count(),
        1
    );
}

struct NoCache;
impl ikigai_core::CachePolicy for NoCache {
    fn admit(&self, _: &ikigai_core::EntryFacts<'_>) -> bool {
        false
    }
    fn victim(&self, _: &[ikigai_core::EntryFacts<'_>]) -> Option<usize> {
        None
    }
}
fn differential(n: usize) {
    use ikigai_core::{Fallback, Space};
    let reference = Arc::new(AtomicBool::new(false));
    let hits = Arc::new(Hits::default());
    let store = Arc::new(ikigai_store::space(
        ikigai_store::DurableStore::in_memory().unwrap(),
    )) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(ReferenceStore {
            inner: store,
            reference: reference.clone(),
            hits: hits.clone(),
        }) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()),
    ]);
    let kernel = ikigai_core::Kernel::with_meta_renderer(
        Arc::new(space),
        Arc::new(ikigai_vocab::TurtleRenderer),
    )
    .with_clock(Arc::new(TickingClock::default()))
    .with_cache_policy(Arc::new(NoCache));
    bulk(&kernel, n);
    let odd = format!("INSERT DATA {{ GRAPH <{G}> {{ <{}> <{NS}status> <{NS}closed>; <{NS}priority> 4; <{NS}state> <{NS}other>; <http://purl.org/dc/terms/modified> \"2026-09-16T00:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime>. }} }}", item(1));
    sink(
        &kernel,
        "urn:iki:store:graph-update",
        &[("graph", G), ("content", &odd)],
    );
    hits.take();
    for (args, narrowed) in [
        (&[("limit", "0")][..], false),
        (&[("limit", "0"), ("labels", "rust")][..], true),
    ] {
        reference.store(true, Ordering::Relaxed);
        let old = source(&kernel, "urn:iki:ledger:next", args);
        let (whole, listed, passed) = hits.take();
        assert_eq!(
            passed, 0,
            "{args:?}: a readiness read bypassed the reference"
        );
        reference.store(false, Ordering::Relaxed);
        let new = source(&kernel, "urn:iki:ledger:next", args);
        let (_, _, reads) = hits.take();
        assert_eq!(old, new, "{n} items, {args:?}");
        if narrowed {
            // The narrowed `next` reads the admitted items and their blockers by name: each of
            // those reads, and no other, went through the original query, and none read the
            // whole ledger.
            assert!(reads >= 1, "{args:?}: no readiness read");
            assert_eq!(
                (whole, listed),
                (0, reads),
                "{args:?}: the original query ran once per narrowed read"
            );
        } else {
            // The unnarrowed `next` reads the whole ledger once, through the original query.
            assert_eq!(reads, 1, "{args:?}: one readiness read");
            assert_eq!(
                (whole, listed),
                (1, 0),
                "{args:?}: the original query ran once over the whole ledger"
            );
        }
    }
}
#[test]
fn ranked_answer_matches_original_query() {
    differential(1000);
}
#[test]
#[ignore]
fn ranked_answer_matches_original_query_at_scale() {
    for n in [5000, 20000] {
        differential(n);
    }
}

// Time each scoped SELECT as the endpoint sees it; decoding and Rust ranking are in the
// difference between these times and the whole call. No query text or data is logged.
type Metrics = Arc<std::sync::Mutex<Vec<(&'static str, std::time::Duration)>>>;
struct MeterStore {
    inner: Arc<dyn ikigai_core::Space>,
    metrics: Metrics,
}
struct MeterEndpoint {
    inner: Arc<dyn ikigai_core::Endpoint>,
    metrics: Metrics,
}
impl ikigai_core::Space for MeterStore {
    fn resolve(
        &self,
        request: &ikigai_core::Request,
        scope: &ikigai_core::Scope,
    ) -> ikigai_core::Resolution {
        let metrics = self.metrics.clone();
        self.inner
            .resolve(request, scope)
            .map_endpoint(move |inner| Arc::new(MeterEndpoint { inner, metrics }) as _)
    }
}
#[async_trait::async_trait]
impl ikigai_core::Endpoint for MeterEndpoint {
    async fn invoke(
        &self,
        inv: &ikigai_core::Invocation<'_>,
    ) -> ikigai_core::Result<ikigai_core::Representation> {
        let kind = if inv.request.target.as_str() == "urn:iki:store:graph-select" {
            inv.inline_str("query").ok().map(|query| {
                if query.starts_with("SELECT ?item ?kind ?number ?title ?status ?priority") {
                    "readiness"
                } else if query.starts_with("SELECT ?item ?o WHERE") {
                    "multivalued"
                } else if query.contains("ledger:readyWhen") {
                    "ready-condition"
                } else if query.contains("?mirror") {
                    "mirror"
                } else {
                    "other"
                }
            })
        } else {
            None
        };
        let start = Instant::now();
        let result = self.inner.invoke(inv).await;
        if let Some(kind) = kind {
            self.metrics.lock().unwrap().push((kind, start.elapsed()));
        }
        result
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn describe(&self) -> ikigai_core::Description {
        self.inner.describe()
    }
}
fn measured_kernel(store: ikigai_store::DurableStore) -> (ikigai_core::Kernel, Metrics) {
    use ikigai_core::{Fallback, Space};
    let metrics = Arc::new(std::sync::Mutex::new(Vec::new()));
    let store = Arc::new(ikigai_store::space(store)) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(MeterStore {
            inner: store,
            metrics: metrics.clone(),
        }) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()),
    ]);
    (
        ikigai_core::Kernel::with_meta_renderer(
            Arc::new(space),
            Arc::new(ikigai_vocab::TurtleRenderer),
        )
        .with_clock(Arc::new(TickingClock::default())),
        metrics,
    )
}

/// Compare the original SELECT with groups of OPTIONAL joins removed. Differences are
/// indicative rather than additive: removing a join can change the store's query plan.
#[test]
#[ignore]
fn measure_query_joins() {
    let path = std::path::PathBuf::from("target/next-joins");
    let _ = std::fs::remove_dir_all(&path);
    let kernel = kernel_over(ikigai_store::DurableStore::open(&path).unwrap());
    bulk(&kernel, 20_000);
    let original = original_query();
    let kind = format!("OPTIONAL {{ ?item <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> ?kind . FILTER(?kind != <{NS}Item>) }} ");
    let priority = format!("OPTIONAL {{ ?item <{NS}priority> ?priority }} ");
    let claim = ["deferred", "claimedBy", "state", "leaseExpires", "awaiting"];
    let vars = ["deferred", "holder", "state", "expires", "awaiting"];
    let mut no_claim = original.clone();
    for (predicate, variable) in claim.into_iter().zip(vars) {
        no_claim = no_claim.replace(
            &format!("OPTIONAL {{ ?item <{NS}{predicate}> ?{variable} }} "),
            "",
        );
    }
    let base = no_claim.replace(&kind, "").replace(&priority, "");
    let variants = [
        ("all", original.clone()),
        ("no-kind", original.replace(&kind, "")),
        ("no-priority", original.replace(&priority, "")),
        ("no-claim-state", no_claim),
        ("base-and-timestamps", base),
    ];
    for (name, query) in variants {
        let start = Instant::now();
        let result = try_verb(
            &kernel,
            ikigai_core::Verb::Source,
            "urn:iki:store:graph-select",
            &[("graph", G), ("query", &query)],
        );
        println!(
            "join={name}: {:?} {}",
            start.elapsed(),
            result
                .as_ref()
                .map(|_| "ok".to_string())
                .unwrap_or_else(|e| e.to_string())
        );
    }
    drop(kernel);
    std::fs::remove_dir_all(path).unwrap();
}

/// Same 20,000-item durable load and CPU saturation as measure_next, with a close condition
/// on every 25th item. Four other readable ledgers hold 5,000 items each and no conditions.
/// Use explicit ledger read grants to time the dashboard path.
#[test]
#[ignore]
fn measure_inventory() {
    use ikigai_core::{Capability, Verb};
    let path = std::path::Path::new("target/inventory-bench");
    let _ = std::fs::remove_dir_all(path);
    let kernel = kernel_over(ikigai_store::DurableStore::open(path).unwrap());
    sink(
        &kernel,
        "urn:iki:ledger:append",
        &[("content", "Inventory benchmark")],
    );
    let n = 20_000;
    bulk(&kernel, n);
    for start in (25..=n).step_by(2500) {
        let mut data = String::new();
        for k in (start..(start + 2500).min(n + 1)).step_by(25) {
            let item = item(k);
            data.push_str(&format!(
                "<{item}> ledger:closeWhen <{item}:c> .
                 <{item}:c> ledger:requires <{item}:r> .
                 <{item}:r> ledger:partyLink ledger:parent .\n"
            ));
        }
        sink(
            &kernel,
            "urn:iki:store:graph-update",
            &[
                ("graph", G),
                (
                    "content",
                    &format!("PREFIX ledger: <{NS}> INSERT DATA {{ GRAPH <{G}> {{ {data} }} }}"),
                ),
            ],
        );
    }
    let names = [
        "default",
        "inventory-a",
        "inventory-b",
        "inventory-c",
        "inventory-d",
    ];
    for name in &names[1..] {
        sink(
            &kernel,
            &format!("urn:iki:ledger:{name}:append"),
            &[("content", "Inventory benchmark")],
        );
        bulk_in(&kernel, 5_000, name);
    }
    let reader = Capability::scoped(
        names
            .into_iter()
            .flat_map(|name| [format!("urn:cap:ledger:read:{name}"), graph_read(name)]),
    );
    let read = || {
        try_as(
            &kernel,
            &reader,
            Verb::Source,
            "urn:iki:ledger:ledgers",
            &[("as", "application/json")],
        )
    };
    for loaded in [false, true] {
        let stop = Arc::new(AtomicBool::new(false));
        let workers: Vec<_> = (0..if loaded {
            std::thread::available_parallelism().unwrap().get() * 4
        } else {
            0
        })
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut x = 1u64;
                    while !stop.load(Ordering::Relaxed) {
                        x = std::hint::black_box(
                            x.wrapping_mul(6364136223846793005).wrapping_add(1),
                        );
                    }
                })
            })
            .collect();
        for run in 0..3 {
            for name in names {
                let graph = format!("urn:iki:ledger:graph:{name}");
                sink(&kernel, "urn:iki:store:graph-update", &[("graph", &graph), ("content", &format!("INSERT DATA {{ GRAPH <{graph}> {{ <urn:bench:cache> <urn:bench:run> \"{loaded}-{run}\" }} }}"))]);
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
            let start = Instant::now();
            let result = read();
            println!(
                "inventory loaded={loaded} run={run}: {:?} {result:?}",
                start.elapsed()
            );
            assert!(result.is_ok());
            // Ledger #5467: real writes to the LARGEST ledger (`default`, 20,001 items), then a
            // read: a claim, and a comment.
            let number = claim_one(&kernel, "default", 100 * usize::from(loaded) + 10 * run + 2);
            let start = Instant::now();
            let result = read();
            println!(
                "inventory claim-in-largest loaded={loaded} run={run}: {:?}",
                start.elapsed()
            );
            assert!(result.is_ok());
            sink(
                &kernel,
                "urn:iki:ledger:comment",
                &[("item", &number), ("content", "A benchmark note")],
            );
            let start = Instant::now();
            let result = read();
            println!(
                "inventory comment-in-largest loaded={loaded} run={run}: {:?}",
                start.elapsed()
            );
            assert!(result.is_ok());
        }
        stop.store(true, Ordering::Relaxed);
        for worker in workers {
            worker.join().unwrap();
        }
    }
    drop(kernel);
    std::fs::remove_dir_all(path).unwrap();
}

/// Claim the first item from `from` on that accepts a claim, and say its number.
fn claim_one(kernel: &ikigai_core::Kernel, ledger: &str, from: usize) -> String {
    let at = if ledger == "default" {
        "urn:iki:ledger:claim".to_string()
    } else {
        format!("urn:iki:ledger:{ledger}:claim")
    };
    (from..)
        .map(|k| k.to_string())
        .find(|number| {
            try_verb(
                kernel,
                ikigai_core::Verb::Sink,
                &at,
                &[
                    ("item", number),
                    ("content", "bench-worker"),
                    ("lease", "30m"),
                ],
            )
            .is_ok()
        })
        .unwrap()
}

/// Ledger #5467: one ledger of 26,000 items alone, the operator's case. A claim, then a read of
/// the list; a comment, then a read. Nine of each; the median is printed.
#[test]
#[ignore]
fn measure_inventory_one_ledger_26000() {
    let path = std::path::Path::new("target/inventory-one-bench");
    let _ = std::fs::remove_dir_all(path);
    let kernel = kernel_over(ikigai_store::DurableStore::open(path).unwrap());
    sink(
        &kernel,
        "urn:iki:ledger:append",
        &[("content", "Inventory benchmark")],
    );
    bulk(&kernel, 26_000);
    let read = || {
        source(
            &kernel,
            "urn:iki:ledger:ledgers",
            &[("as", "application/json")],
        )
    };
    read();
    let median = |mut times: Vec<std::time::Duration>| {
        times.sort();
        times[times.len() / 2]
    };
    let (mut claims, mut comments) = (Vec::new(), Vec::new());
    for run in 0..9 {
        let number = claim_one(&kernel, "default", 10 * run + 2);
        let start = Instant::now();
        read();
        claims.push(start.elapsed());
        sink(
            &kernel,
            "urn:iki:ledger:comment",
            &[("item", &number), ("content", "A benchmark note")],
        );
        let start = Instant::now();
        read();
        comments.push(start.elapsed());
    }
    println!(
        "one ledger of 26,000: claim then list {:?} {claims:?}",
        median(claims.clone())
    );
    println!(
        "one ledger of 26,000: comment then list {:?} {comments:?}",
        median(comments.clone())
    );
    // The list of a ledger nobody wrote to since its last read: the kernel's cached answer.
    let mut quiet = Vec::new();
    for _ in 0..9 {
        let start = Instant::now();
        read();
        quiet.push(start.elapsed());
    }
    println!("one ledger of 26,000: list again {:?}", median(quiet));
    drop(kernel);
    std::fs::remove_dir_all(path).unwrap();
}

/// Ledger #5503: one ledger of 26,000 items with 1 in 25 open (the others closed by a status
/// edit, which is all readiness reads), and one with a ready condition on 1 item in 10. A claim,
/// then a read of the list, nine times; the median is printed.
#[test]
#[ignore]
fn measure_inventory_one_ledger_26000_cases() {
    for case in ["1 in 25 open", "ready condition on 1 in 10"] {
        let path = std::path::Path::new("target/inventory-cases-bench");
        let _ = std::fs::remove_dir_all(path);
        let kernel = kernel_over(ikigai_store::DurableStore::open(path).unwrap());
        sink(
            &kernel,
            "urn:iki:ledger:append",
            &[("content", "Inventory benchmark")],
        );
        bulk(&kernel, 26_000);
        if case == "1 in 25 open" {
            let s = "https://ikigai-rs.dev/ns/ledger#status";
            let o = "https://ikigai-rs.dev/ns/ledger#open";
            let c = "https://ikigai-rs.dev/ns/ledger#closed";
            let n = "https://ikigai-rs.dev/ns/ledger#number";
            sink(
                &kernel,
                "urn:iki:store:graph-update",
                &[
                    ("graph", G),
                    (
                        "content",
                        &format!(
                            "DELETE {{ GRAPH <{G}> {{ ?i <{s}> <{o}> }} }} \
                         INSERT {{ GRAPH <{G}> {{ ?i <{s}> <{c}> }} }} \
                         WHERE {{ GRAPH <{G}> {{ ?i <{s}> <{o}> ; <{n}> ?k \
                         FILTER(?k > 30 && FLOOR(?k / 25) != ?k / 25) }} }}"
                        ),
                    ),
                ],
            );
        } else {
            bulk_ready_conditions(&kernel, 26_000);
        }
        let read = || {
            source(
                &kernel,
                "urn:iki:ledger:ledgers",
                &[("as", "application/json")],
            )
        };
        println!("{case}: {}", read());
        let mut claims = Vec::new();
        for run in 0..9 {
            sink(
                &kernel,
                "urn:iki:ledger:comment",
                &[
                    ("item", &(25 * run + 25).to_string()),
                    ("content", "A benchmark note"),
                ],
            );
            let start = Instant::now();
            read();
            claims.push(start.elapsed());
        }
        claims.sort();
        println!(
            "one ledger of 26,000, {case}: comment then list {:?} {claims:?}",
            claims[4]
        );
        drop(kernel);
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
#[ignore]
fn measure_exclusion_faces_50000_open() {
    // Each sample gets a fresh store, endpoint caches and clock. Rotate both
    // dimensions so each mode and each face goes first once.
    let mut faces = ["text/plain", "application/json", "text/turtle"];
    let mut modes = ["all", "count", "none"];
    for run in 1..=3 {
        for face in faces {
            for excluded in modes {
                let kernel = kernel();
                bulk(&kernel, 66_666);
                let start = Instant::now();
                let answer = source(
                    &kernel,
                    "urn:iki:ledger:next",
                    &[("as", face), ("excluded", excluded)],
                );
                let elapsed = start.elapsed();
                println!(
                    "run={run} face={face} excluded={excluded} bytes={} seconds={:.6}",
                    answer.len(),
                    elapsed.as_secs_f64()
                );
            }
        }
        faces.rotate_left(1);
        modes.rotate_left(1);
    }
}

/// Ledger #5503: would the list's totals (`items`, `open`) be cheaper from counting reads than
/// from today's join of every item to its status? Times each query alone, through the store,
/// at 26,000 items (3 in 4 open), with the store's query cache defeated by a write before each.
#[test]
#[ignore]
fn measure_inventory_totals_26000() {
    let path = std::path::Path::new("target/inventory-totals-bench");
    let _ = std::fs::remove_dir_all(path);
    let kernel = kernel_over(ikigai_store::DurableStore::open(path).unwrap());
    sink(
        &kernel,
        "urn:iki:ledger:append",
        &[("content", "Totals benchmark")],
    );
    bulk(&kernel, 26_000);
    let ns = "https://ikigai-rs.dev/ns/ledger#";
    let a = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
    let today = format!(
        "SELECT ?g (COUNT(DISTINCT ?item) AS ?items) (COUNT(DISTINCT ?openItem) AS ?open) WHERE {{ \
         {{ SELECT DISTINCT ?g WHERE {{ GRAPH ?g {{ ?counter <{a}> <{ns}Counter> }} }} }} \
         OPTIONAL {{ GRAPH ?g {{ ?item <{a}> <{ns}Item> ; <{ns}status> ?status }} \
         BIND(IF(?status = <{ns}open>, ?item, ?unbound) AS ?openItem) }} }} GROUP BY ?g ORDER BY ?g"
    );
    let counting = [
        format!("SELECT (COUNT(DISTINCT ?item) AS ?n) WHERE {{ GRAPH <{G}> {{ ?item <{a}> <{ns}Item> }} }}"),
        format!("SELECT (COUNT(DISTINCT ?item) AS ?n) WHERE {{ GRAPH <{G}> {{ ?item <{a}> <{ns}Item> MINUS {{ ?item <{ns}status> ?s }} }} }}"),
        format!("SELECT (COUNT(DISTINCT ?item) AS ?n) WHERE {{ GRAPH <{G}> {{ ?item <{ns}status> <{ns}open> }} }}"),
        format!("SELECT (COUNT(DISTINCT ?item) AS ?n) WHERE {{ GRAPH <{G}> {{ ?item <{ns}status> <{ns}open> MINUS {{ ?item <{a}> <{ns}Item> }} }} }}"),
    ];
    let time = |queries: &[String]| {
        let mut runs = Vec::new();
        for run in 0..9 {
            sink(&kernel, "urn:iki:store:graph-update", &[("graph", G), ("content", &format!("INSERT DATA {{ GRAPH <{G}> {{ <urn:bench:totals> <urn:bench:run> {run} }} }}"))]);
            let start = Instant::now();
            for q in queries {
                std::hint::black_box(select(&kernel, q));
            }
            runs.push(start.elapsed());
        }
        runs.sort();
        runs[4]
    };
    println!(
        "totals today: {:?} {}",
        time(std::slice::from_ref(&today)),
        select(&kernel, &today)
    );
    println!("totals from four counting reads: {:?}", time(&counting));
    for q in &counting {
        println!(
            "  {:?} {}",
            time(std::slice::from_ref(q)),
            select(&kernel, q).trim()
        );
    }
    drop(kernel);
    std::fs::remove_dir_all(path).unwrap();
}
