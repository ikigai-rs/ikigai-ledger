//! Manual measurements of `next` over a queue-shaped ledger (ledger #5009):
//! `cargo test --release --test next_profile -- --ignored --nocapture`.
//!
//! Not part of the default run. Each sample uses a new RocksDB store under `target/`, with
//! the production 15 s store budget. A graph write before a call makes it cold (the store's
//! cache is invalidated); a second call with no write between is warm. Every scoped SELECT
//! the call makes is timed at the store endpoint; the remainder of the call is decoding, the
//! `blocks` graph and cycle check, leverage, readiness, ranking and rendering, which run in
//! Rust. `NEXT_PROFILE_SIZES=1000,5000` picks other sizes. See `docs/next-profile.md`.
mod common;
use common::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

const G: &str = "urn:iki:ledger:graph:default";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#dateTime";

fn item(k: usize) -> String {
    format!("urn:iki:ledger:default:item:queue{k:06}0000000000000")
}

/// What the queue looks like. Percentages are of the open items.
#[derive(Clone, Copy)]
struct Queue {
    claimed: usize,
    /// Of the claimed, how many percent have an expired lease.
    expired: usize,
    deferred: usize,
    /// Percent of items that block the next one (a `blocks` edge each).
    blocks: usize,
    /// One chain through every item instead: `k blocks k+1`.
    chain: bool,
    labels: bool,
}

const TYPICAL: Queue = Queue {
    claimed: 40,
    expired: 25,
    deferred: 5,
    blocks: 10,
    chain: false,
    labels: true,
};

fn build(kernel: &ikigai_core::Kernel, n: usize, q: Queue) {
    for start in (1..=n).step_by(400) {
        let mut data = String::new();
        for k in start..=(start + 399).min(n) {
            let status = if k % 20 == 0 { "closed" } else { "open" };
            data.push_str(&format!("<{}> a <{NS}Item>; <{NS}number> {k}; <http://purl.org/dc/terms/title> \"queue job {k}\"; <{NS}status> <{NS}{status}>; <{NS}priority> {}; <http://purl.org/dc/terms/created> \"2026-12-01T00:00:00Z\"^^<{XSD}>; <http://purl.org/dc/terms/modified> \"2026-12-{:02}T00:00:00Z\"^^<{XSD}>.\n", item(k), k % 5, 1 + k % 15));
            if q.labels {
                if k % 3 == 0 {
                    data.push_str(&format!("<{}> <{NS}label> \"rust\".\n", item(k)));
                }
                if k % 7 == 0 {
                    data.push_str(&format!("<{}> <{NS}label> \"ops\".\n", item(k)));
                }
            }
            if k % 100 < q.claimed {
                let expired = (k / 100) % 100 < q.expired;
                let expiry = if expired {
                    "2026-12-01T00:00:00Z"
                } else {
                    "2027-12-01T00:00:00Z"
                };
                data.push_str(&format!("<{}> <{NS}claimedBy> \"worker{}\"; <{NS}leaseExpires> \"{expiry}\"^^<{XSD}>.\n", item(k), k % 40));
            }
            if k % 100 >= 100 - q.deferred {
                data.push_str(&format!("<{}> <{NS}deferred> true.\n", item(k)));
            }
            if k < n && (q.chain || (k * 7) % 100 < q.blocks) {
                data.push_str(&format!("<{}> <{NS}blocks> <{}>.\n", item(k), item(k + 1)));
            }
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

type Metrics = Arc<std::sync::Mutex<Vec<(String, Duration)>>>;
struct Meter {
    inner: Arc<dyn ikigai_core::Space>,
    metrics: Metrics,
}
struct MeterEndpoint {
    inner: Arc<dyn ikigai_core::Endpoint>,
    metrics: Metrics,
}
impl ikigai_core::Space for Meter {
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
fn label(query: &str) -> String {
    if query.starts_with("SELECT ?item ?kind ?number ?title ?status ?priority") {
        "readiness SELECT".into()
    } else if let Some(rest) = query.strip_prefix("SELECT ?item ?o WHERE") {
        let p = rest
            .rsplit('#')
            .next()
            .unwrap_or("")
            .split('>')
            .next()
            .unwrap_or("");
        format!("scan {p}")
    } else if query.contains("?mirror") {
        "mirror SELECT".into()
    } else {
        format!("other: {}", query.chars().take(48).collect::<String>())
    }
}
#[async_trait::async_trait]
impl ikigai_core::Endpoint for MeterEndpoint {
    async fn invoke(
        &self,
        inv: &ikigai_core::Invocation<'_>,
    ) -> ikigai_core::Result<ikigai_core::Representation> {
        let kind = (inv.request.target.as_str() == "urn:iki:store:graph-select")
            .then(|| inv.inline_str("query").ok().map(label))
            .flatten();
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

fn kernel(store: ikigai_store::DurableStore) -> (ikigai_core::Kernel, Metrics) {
    use ikigai_core::{Fallback, Space};
    let metrics: Metrics = Arc::new(std::sync::Mutex::new(Vec::new()));
    let space = Fallback::new(vec![
        Arc::new(Meter {
            inner: Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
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

fn ms(d: Duration) -> String {
    format!("{:.0}", d.as_secs_f64() * 1000.0)
}

/// One cold call (after a write) and one warm call. Prints a table row.
fn sample(
    kernel: &ikigai_core::Kernel,
    metrics: &Metrics,
    name: &str,
    n: usize,
    args: &[(&str, &str)],
    detail: bool,
) {
    static RUN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let run = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    sink(kernel, "urn:iki:store:graph-update", &[("graph", G), ("content", &format!("INSERT DATA {{ GRAPH <{G}> {{ <urn:bench:cache> <urn:bench:run> \"{run}\" }} }}"))]);
    metrics.lock().unwrap().clear();
    let start = Instant::now();
    let cold = try_verb(
        kernel,
        ikigai_core::Verb::Source,
        "urn:iki:ledger:next",
        args,
    );
    let cold_time = start.elapsed();
    let steps = metrics.lock().unwrap().clone();
    let selects: Duration = steps.iter().map(|(_, d)| *d).sum();
    metrics.lock().unwrap().clear();
    let start = Instant::now();
    let _ = try_verb(
        kernel,
        ikigai_core::Verb::Source,
        "urn:iki:ledger:next",
        args,
    );
    let warm_time = start.elapsed();
    let outcome = cold
        .as_ref()
        .map(|s| s.len().to_string() + " B")
        .unwrap_or_else(|e| e.to_string().chars().take(60).collect());
    println!(
        "| {n} | {name} | {} | {} | {} | {} | {outcome} |",
        ms(cold_time),
        ms(selects),
        ms(cold_time.saturating_sub(selects)),
        ms(warm_time),
    );
    if detail {
        for (kind, d) in steps {
            println!("|   | step: {kind} | {} ms |||||", ms(d));
        }
    }
}

fn sizes() -> Vec<usize> {
    std::env::var("NEXT_PROFILE_SIZES")
        .map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_else(|_| vec![1000, 5000, 20000, 50000])
}

fn open_store(tag: &str, n: usize, q: Queue) -> (ikigai_core::Kernel, Metrics, std::path::PathBuf) {
    let path = std::path::PathBuf::from(format!("target/next-profile-{tag}-{n}"));
    let _ = std::fs::remove_dir_all(&path);
    let store = ikigai_store::DurableStore::open(&path).unwrap();
    let (setup, _) = kernel(store.clone());
    build(&setup, n, q);
    drop(setup);
    let budget = ikigai_store::TimeBudget::new(Duration::from_secs(15))
        .with_ceiling(Duration::from_secs(15));
    let (kernel, metrics) = kernel(store.with_time_budget(budget));
    (kernel, metrics, path)
}

const HEAD: &str = "| open items | call | cold ms | store SELECTs ms | rest (Rust) ms | warm ms | answer |\n|---:|---|---:|---:|---:|---:|---|";

/// Requirement 1 and 2: the size table and, at each size, every SELECT on its own.
#[test]
#[ignore]
fn next_by_size() {
    println!("{HEAD}");
    for n in sizes() {
        let (kernel, metrics, path) = open_store("size", n, TYPICAL);
        let json = [("as", "application/json")];
        let calls: [(&str, Vec<(&str, &str)>); 5] = [
            ("plain, no query", vec![]),
            ("json", json.to_vec()),
            (
                "json omit=body,comments,attribution",
                vec![
                    ("as", "application/json"),
                    ("omit", "body,comments,attribution"),
                ],
            ),
            (
                "json comments=none",
                vec![("as", "application/json"), ("comments", "none")],
            ),
            (
                "json omit=… comments=none",
                vec![
                    ("as", "application/json"),
                    ("omit", "body,comments,attribution"),
                    ("comments", "none"),
                ],
            ),
        ];
        for (name, args) in &calls {
            sample(&kernel, &metrics, name, n, args, false);
        }
        sample(
            &kernel,
            &metrics,
            "plain, labels=rust",
            n,
            &[("labels", "rust")],
            false,
        );
        sample(
            &kernel,
            &metrics,
            "plain, limit=1 (per-step)",
            n,
            &[("limit", "1")],
            true,
        );
        drop(kernel);
        let _ = std::fs::remove_dir_all(path);
    }
}

/// Requirement 3: which shapes move the cold cost at a fixed size (20,000 open by default).
#[test]
#[ignore]
fn next_by_shape() {
    let n: usize = std::env::var("NEXT_PROFILE_SHAPE_SIZE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20000);
    println!("{HEAD}");
    let shapes: [(&str, Queue); 9] = [
        ("typical (40% claimed, 10% blocks)", TYPICAL),
        (
            "nothing claimed",
            Queue {
                claimed: 0,
                ..TYPICAL
            },
        ),
        (
            "90% claimed",
            Queue {
                claimed: 90,
                ..TYPICAL
            },
        ),
        (
            "90% claimed, all expired",
            Queue {
                claimed: 90,
                expired: 100,
                ..TYPICAL
            },
        ),
        (
            "no blocks edges",
            Queue {
                blocks: 0,
                ..TYPICAL
            },
        ),
        (
            "50% blocks edges",
            Queue {
                blocks: 50,
                ..TYPICAL
            },
        ),
        (
            "one chain through every item",
            Queue {
                chain: true,
                ..TYPICAL
            },
        ),
        (
            "no labels",
            Queue {
                labels: false,
                ..TYPICAL
            },
        ),
        (
            "bare: no claims, defers, blocks, labels",
            Queue {
                claimed: 0,
                deferred: 0,
                blocks: 0,
                labels: false,
                ..TYPICAL
            },
        ),
    ];
    for (name, q) in shapes {
        let (kernel, metrics, path) = open_store("shape", n, q);
        sample(&kernel, &metrics, name, n, &[("limit", "1")], true);
        drop(kernel);
        let _ = std::fs::remove_dir_all(path);
    }
}

/// Where inside the readiness SELECT the time goes: the query as `load_open_for_readiness`
/// sends it, then with one part taken out. Differences are indicative, not additive.
#[test]
#[ignore]
fn readiness_select_ablation() {
    let rdf = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
    let dc = "http://purl.org/dc/terms/";
    let recency = format!("COALESCE(<{XSD}>(?modified), <{XSD}>(?created))");
    let optional = |p: &str, var: &str| format!("OPTIONAL {{ ?item <{p}> ?{var} }}\n");
    let kind = format!("OPTIONAL {{ ?item <{rdf}> ?kind . FILTER(?kind != <{NS}Item>) }}\n");
    let times = format!(
        "{}{}",
        optional(&format!("{dc}created"), "created"),
        optional(&format!("{dc}modified"), "modified")
    );
    let claim: String = [
        ("deferred", "deferred"),
        ("claimedBy", "holder"),
        ("state", "state"),
        ("leaseExpires", "expires"),
        ("awaiting", "awaiting"),
    ]
    .iter()
    .map(|(p, v)| optional(&format!("{NS}{p}"), v))
    .collect();
    let prio = optional(&format!("{NS}priority"), "priority");
    let query = |inner_only: bool,
                 order: bool,
                 kind: &str,
                 times: &str,
                 prio: &str,
                 claim: &str| {
        let inner = format!("{{ SELECT ?item ?number ?title ?status WHERE {{ ?item <{rdf}> <{NS}Item> ; <{NS}number> ?number ; <{dc}title> ?title ; <{NS}status> ?status . FILTER EXISTS {{ ?item <{NS}status> <{NS}open> }} }} }}\n");
        let rest = if inner_only {
            String::new()
        } else {
            format!("{times}{kind}{prio}{claim}")
        };
        format!(
            "SELECT * WHERE {{ GRAPH <{G}> {{ {inner}{rest} }} }}{}",
            if order {
                format!(" ORDER BY DESC({recency}) DESC(?number)")
            } else {
                String::new()
            }
        )
    };
    let n: usize = std::env::var("NEXT_PROFILE_SHAPE_SIZE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20000);
    let (kernel, _m, path) = open_store("ablation", n, TYPICAL);
    let variants = [
        ("as sent", query(false, true, &kind, &times, &prio, &claim)),
        (
            "no ORDER BY",
            query(false, false, &kind, &times, &prio, &claim),
        ),
        (
            "no claim/state OPTIONALs",
            query(false, true, &kind, &times, &prio, ""),
        ),
        (
            "no timestamps OPTIONALs",
            query(false, true, &kind, "", &prio, &claim),
        ),
        (
            "no kind OPTIONAL",
            query(false, true, "", &times, &prio, &claim),
        ),
        (
            "inner SELECT only, no ORDER BY",
            query(true, false, &kind, &times, &prio, &claim),
        ),
        (
            "inner SELECT only, ORDER BY (recency unbound)",
            query(true, true, &kind, &times, &prio, &claim),
        ),
    ];
    println!("| open items | readiness SELECT variant | ms | rows |\n|---:|---|---:|---:|");
    for (name, q) in variants {
        for _ in 0..2 {
            sink(&kernel, "urn:iki:store:graph-update", &[("graph", G), ("content", &format!("INSERT DATA {{ GRAPH <{G}> {{ <urn:bench:cache> <urn:bench:v> \"{name}{:?}\" }} }}", Instant::now()))]);
        }
        let start = Instant::now();
        let out = try_verb(
            &kernel,
            ikigai_core::Verb::Source,
            "urn:iki:store:graph-select",
            &[("graph", G), ("query", &q)],
        );
        let took = start.elapsed();
        let rows = out
            .as_ref()
            .map(|s| s.matches("\"item\"").count().to_string())
            .unwrap_or_else(|e| e.to_string().chars().take(60).collect());
        println!("| {n} | {name} | {} | {rows} |", ms(took));
    }
    drop(kernel);
    let _ = std::fs::remove_dir_all(path);
}
