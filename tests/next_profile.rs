//! `next` against a queue-shaped ledger (ledger #5009). Manual, not part of the default run:
//!
//! ```sh
//! cargo test --release --test next_profile -- --ignored --nocapture --test-threads=1
//! ```
//!
//! See `docs/next-profile.md` for the fixture, the tables and the diagnosis. The manual tests:
//!
//! - `next_by_size`: 1,000, 5,000, 20,000 and 50,000 open items in a RocksDB store. A cold
//!   `next` (after a graph write, which cuts the kernel's cached answer) and a warm one (the
//!   same request again), for the plain face, the JSON face, and the JSON face with
//!   `omit=body,comments,attribution comments=none`.
//! - `next_steps`: at the largest size, each SELECT the store runs and each step in Rust,
//!   timed separately, through the crate's public `select` and `model` functions.
//! - `next_by_shape`: one size, the ledger's shape varied one property at a time.
//! - `next_query_variants`: the SELECTs `next` sends, each with one change, at the store
//!   door; the offers query's two forms are asserted to return the same rows.
//! - `next_under_writes`: four readers calling `next` while a writer cuts the cache.
//!
//! One test here is NOT ignored and runs in the default `cargo test`:
//! `offers_query_forms_agree`, which holds the narrow fix's offers query to 0.27.6's rows on a
//! small queue with offers and places on free, claimed and closed items.
//!
//! `NEXT_PROFILE_SIZES=1000,5000`, `NEXT_PROFILE_SHAPE_SIZE=20000` and
//! `NEXT_PROFILE_SHAPES=queue,closed` (names that contain one of them) narrow a run;
//! `NEXT_PROFILE_SPARQL=1` prints the text of each SELECT `next_steps` times. Sizes are open
//! items; the fixture also holds closed items, their events and transitions, as a queue
//! ledger that has run for a while does. One process, one thread, no contention: these are
//! single-call costs, not an operator's tail latencies.
mod common;
use common::*;
use ikigai_core::{Endpoint, Fallback, Kernel, Space, Verb};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const G: &str = "urn:iki:ledger:graph:default";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const DC: &str = "http://purl.org/dc/terms/";
const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

const RARE_ITEM: usize = 3;

/// What a queue ledger looks like, one property at a time.
#[derive(Clone, Copy, Debug)]
struct Shape {
    /// Open items.
    open: usize,
    /// Closed items per open item: a queue's history.
    closed_per_open: usize,
    /// Percent of open items claimed by a worker on a lease.
    claimed: usize,
    /// Percent of the claimed items whose lease has run out.
    expired: usize,
    /// Percent of open items deferred.
    deferred: usize,
    /// Percent of open items that block the next item (`blocks` edges).
    blocks: usize,
    /// Percent of the claimed items with a live waiter queued on them.
    waiting: usize,
    /// Comments per item.
    comments: usize,
    /// Percent of all items (open free, open claimed, closed) with a recorded offer and a
    /// live place on them; the same share again with only a live place, and with only an
    /// expired one. 0 in a queue: `next`'s offers query then finds nothing.
    offered: usize,
    /// One open item of a rare kind among open and closed items of a common one (the
    /// operator's queue: its worker asks for the rare class).
    rare: bool,
}

impl Shape {
    fn queue(open: usize) -> Shape {
        Shape {
            open,
            closed_per_open: 1,
            claimed: 30,
            expired: 10,
            deferred: 5,
            blocks: 5,
            waiting: 10,
            comments: 1,
            offered: 0,
            rare: false,
        }
    }
}

fn item(k: usize) -> String {
    format!("urn:iki:ledger:default:item:q{k:08}00000000000000000")
}

fn ts(seconds: usize) -> String {
    let base = 1_789_430_400u64 - 90 * 86_400; // ninety days before the clock starts
    let at = base + seconds as u64;
    format!(
        "\"{}\"^^<{XSD}dateTime>",
        ikigai_ledger::sparql::iso8601(at * 1000)
    )
}

/// Turtle-ish N-Triples body for one item `k` (`open` or closed), its events, comments and
/// transitions, in the shapes the ledger's own writes leave (see the probe in the doc).
/// Whether item `k` falls in the `p` percent a property picks with `salt`.
fn pct(k: usize, p: usize, salt: usize) -> bool {
    (k * 7919 + salt * 104_729) % 100 < p
}

/// The offer picks: a hash, not `pct`'s window, which would never place an offer on a
/// claimed item (`pct`'s picks are windows of `19k mod 100`, so two of them overlap only when
/// their windows do).
fn offered(k: usize, p: usize, salt: u64) -> bool {
    ((k as u64 ^ (salt << 40)).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33) % 100 < p as u64
}

/// Fixed counts of admitted items (`labels=n500` admits 500 open items, spread evenly), to
/// locate where the narrowed read stops being faster.
const COUNTS: [usize; 5] = [500, 750, 1000, 1500, 2000];

/// Labels that admit a known share of the open items (`labels=s1` and so on), a fixed count
/// of them (`labels=n500` and so on), and one item. `i` is the open item's index among `open`.
fn spread_labels(k: usize, open: bool, i: usize, n: usize) -> String {
    let mut out = String::new();
    if !open {
        return out;
    }
    for count in COUNTS {
        if count <= n {
            let stride = n / count;
            if i.is_multiple_of(stride) && i / stride < count {
                out.push_str(&format!("; <{NS}label> \"n{count}\""));
            }
        }
    }
    for (label, every) in [("s1", 100), ("s5", 20), ("s10", 10), ("s20", 5)] {
        if k.is_multiple_of(every) {
            out.push_str(&format!("; <{NS}label> \"{label}\""));
        }
    }
    if k == RARE_ITEM {
        out.push_str(&format!("; <{NS}label> \"s0\""));
    }
    out
}

fn one(shape: &Shape, k: usize, open: bool, seq: &mut usize, out: &mut String) {
    let it = item(k);
    let pct = |p: usize, salt: usize| pct(k, p, salt);
    let created = ts(k * 10);
    let modified = ts(k * 10 + 5);
    out.push_str(&format!(
        "<{it}> <{RDF_TYPE}> <{NS}Item>; <{NS}number> {k}; <{DC}title> \"queued job {k}\"; \
         <{NS}body> \"Run the job for input {k}.\"; <{NS}status> <{NS}{}>; <{NS}priority> {}; \
         <{DC}created> {created}; <{DC}modified> {modified}; <{NS}committedAt> {created}; \
         <{NS}itemRevision> 2; <{NS}label> \"queue\"; <{NS}label> \"{}\"{}.\n",
        if open { "open" } else { "closed" },
        k % 4,
        ["gpu", "cpu", "io"][k % 3],
        spread_labels(
            k,
            open,
            k.saturating_sub(shape.open * shape.closed_per_open + 1),
            shape.open
        )
    ));
    if shape.rare {
        let kind = if open && k == RARE_ITEM {
            "Rare"
        } else {
            "Common"
        };
        out.push_str(&format!(
            "<{it}> <{RDF_TYPE}> <urn:example:ledger:{kind}>.\n"
        ));
    }
    *seq += 1;
    out.push_str(&format!(
        "<urn:iki:ledger:default:transition:seq:{s}> <{RDF_TYPE}> <{NS}Transition>; <{DC}created> {created}; \
         <{NS}transitionEvent> <{it}>; <{NS}transitionItem> <{it}>; <{NS}transitionKind> \"filed\"; \
         <{NS}transitionSeq> {s}.\n",
        s = *seq
    ));
    for c in 0..shape.comments {
        out.push_str(&format!(
            "<urn:iki:ledger:default:comment:q{k:08}c{c:02}> <{RDF_TYPE}> <{NS}Comment>; <{DC}created> {modified}; \
             <{NS}body> \"progress {c}\"; <{NS}committedAt> {modified}; <{NS}itemRevision> 2; <{NS}onItem> <{it}>.\n"
        ));
    }
    let claimed = !open || pct(shape.claimed, 1);
    let place = |tag: &str, expires: &str| {
        format!(
            "<{it}:wait:{tag}{k:08}> <{RDF_TYPE}> <{NS}WaitPlace>; <{NS}waitsOn> <{it}>; \
             <{NS}waiter> \"waiter-{tag}{k}\"; <{NS}waiterPrincipal> <urn:next-profile:waiter>; \
             <{NS}askedAt> {modified}; <{NS}waitSeq> 2; \
             <{NS}waitExpires> \"{expires}\"^^<{XSD}dateTime>.\n"
        )
    };
    if offered(k, shape.offered, 6) {
        out.push_str(&format!(
            "<{it}> <{NS}offeredTo> <{it}:wait:o{k:08}>; \
             <{NS}offerExpires> \"2027-01-01T00:00:00Z\"^^<{XSD}dateTime>; <{NS}offerAfterEpoch> 0.\n"
        ));
        out.push_str(&place("o", "2027-01-01T00:00:00Z"));
    }
    if offered(k, shape.offered, 7) {
        out.push_str(&place("l", "2027-01-01T00:00:00Z"));
    }
    if offered(k, shape.offered, 8) {
        out.push_str(&place("x", "2026-09-01T00:00:00Z"));
    }
    if claimed {
        let event = format!("{it}:claim:c{k:08}");
        out.push_str(&format!(
            "<{event}> <{RDF_TYPE}> <{NS}ClaimEvent>; <{DC}created> {modified}; <{NS}claimKind> <{NS}machine>; \
             <{NS}claimedBy> \"worker-{w}\"; <{NS}committedAt> {modified}; <{NS}itemRevision> 1; <{NS}onItem> <{it}>.\n",
            w = k % 64
        ));
        *seq += 1;
        out.push_str(&format!(
            "<urn:iki:ledger:default:transition:seq:{s}> <{RDF_TYPE}> <{NS}Transition>; <{DC}created> {modified}; \
             <{NS}transitionEpoch> 1; <{NS}transitionEvent> <{event}>; <{NS}transitionItem> <{it}>; \
             <{NS}transitionKind> \"claimed\"; <{NS}transitionSeq> {s}.\n",
            s = *seq
        ));
    }
    if open {
        if claimed {
            // The clock starts at 2026-09-15; a running lease ends after it, an expired one before.
            let expires = if pct(shape.expired, 2) {
                "\"2026-09-01T00:00:00Z\""
            } else {
                "\"2027-01-01T00:00:00Z\""
            };
            out.push_str(&format!(
                "<{it}> <{NS}claimedBy> \"worker-{w}\"; <{NS}claimedAt> {modified}; <{NS}claimEpoch> 1; \
                 <{NS}claimKind> <{NS}machine>; <{NS}lease> \"PT30M\"^^<{XSD}duration>; \
                 <{NS}leaseExpires> {expires}^^<{XSD}dateTime>.\n",
                w = k % 64
            ));
            if pct(shape.waiting, 3) {
                out.push_str(&format!(
                    "<{it}:wait:w{k:08}> <{RDF_TYPE}> <{NS}WaitPlace>; <{NS}waitsOn> <{it}>; \
                     <{NS}waiter> \"waiter-{k}\"; <{NS}waiterPrincipal> <urn:next-profile:waiter>; \
                     <{NS}askedAt> {modified}; <{NS}waitSeq> 1; \
                     <{NS}waitExpires> \"2027-01-01T00:00:00Z\"^^<{XSD}dateTime>.\n"
                ));
            }
        } else if pct(shape.deferred, 4) {
            out.push_str(&format!("<{it}> <{NS}deferred> true.\n"));
        }
        if pct(shape.blocks, 5) {
            out.push_str(&format!("<{it}> <{NS}blocks> <{}>.\n", item(k + 1)));
        }
    } else {
        let at = ts(k * 10 + 7);
        out.push_str(&format!(
            "<{it}> <{NS}claimEpoch> 1; <{NS}closedAt> {at}; <{NS}closedReason> <{NS}done>.\n\
             <{it}:status:s{k:08}> <{RDF_TYPE}> <{NS}StatusEvent>; <{DC}created> {at}; <{NS}closedReason> <{NS}done>; \
             <{NS}committedAt> {at}; <{NS}eventSequence> 1; <{NS}itemRevision> 3; <{NS}onItem> <{it}>; \
             <{NS}status> <{NS}closed>.\n\
             <{it}:release:r{k:08}> <{RDF_TYPE}> <{NS}ReleaseEvent>; <{DC}created> {at}; <{NS}claimKind> <{NS}machine>; \
             <{NS}claimedBy> \"worker-{w}\"; <{NS}committedAt> {at}; <{NS}itemRevision> 4; <{NS}onItem> <{it}>; \
             <{NS}releaseReason> \"closed\".\n",
            w = k % 64
        ));
        for kind in ["closed", "released"] {
            *seq += 1;
            out.push_str(&format!(
                "<urn:iki:ledger:default:transition:seq:{s}> <{RDF_TYPE}> <{NS}Transition>; <{DC}created> {at}; \
                 <{NS}transitionEpoch> 1; <{NS}transitionEvent> <{it}>; <{NS}transitionItem> <{it}>; \
                 <{NS}transitionKind> \"{kind}\"; <{NS}transitionSeq> {s}.\n",
                s = *seq
            ));
        }
    }
}

/// Fill the default ledger: closed items first (the history), then the open ones.
fn fill(kernel: &Kernel, shape: &Shape) {
    let closed = shape.open * shape.closed_per_open;
    let total = closed + shape.open;
    let mut seq = 0;
    let mut data = String::new();
    let flush = |data: &mut String| {
        if data.is_empty() {
            return;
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
        data.clear();
    };
    for k in 1..=total {
        one(shape, k, k > closed, &mut seq, &mut data);
        if data.len() > 700_000 {
            flush(&mut data);
        }
    }
    data.push_str(&format!(
        "<urn:iki:ledger:default:counter> <{RDF_TYPE}> <{NS}Counter>; <{NS}lastNumber> {total}.\n\
         <urn:iki:ledger:default:transition> <{NS}transitionHead> {seq}.\n"
    ));
    flush(&mut data);
}

// ------------------------------------------------------------------- the meter

/// Each SELECT the store answered during a call: what kind, and how long it took at the
/// store door (evaluation and serialization; the ledger's decoding is not in it).
type Samples = Arc<Mutex<Vec<(String, Duration, String)>>>;

fn kind_of(query: &str) -> String {
    let scan = |p: &str| query.contains(&format!("<{NS}{p}> ?o"));
    if query.starts_with("SELECT ?item ?kind ?number ?title ?status ?priority") {
        "readiness".into()
    } else if query.starts_with("SELECT ?item ?o WHERE") {
        let p = ["label", "about", "blocks", "parent", "related", "causedBy"]
            .into_iter()
            .find(|p| scan(p))
            .unwrap_or("?");
        format!("scan {p}")
    } else if query.contains("?mirror") {
        "mirrors".into()
    } else if query.contains(&format!("<{NS}offeredTo>")) {
        "offers".into()
    } else if query.starts_with("SELECT ?item ?kind ?number ?title ?body") {
        "full records".into()
    } else if query.starts_with("SELECT ?item ?child") {
        "children".into()
    } else {
        format!("other: {}", &query[..query.len().min(60)])
    }
}

struct Meter {
    inner: Arc<dyn Space>,
    samples: Samples,
}
struct MeterEndpoint {
    inner: Arc<dyn Endpoint>,
    samples: Samples,
}
impl Space for Meter {
    fn resolve(
        &self,
        request: &ikigai_core::Request,
        scope: &ikigai_core::Scope,
    ) -> ikigai_core::Resolution {
        let samples = self.samples.clone();
        self.inner
            .resolve(request, scope)
            .map_endpoint(move |inner| Arc::new(MeterEndpoint { inner, samples }) as _)
    }
}
#[async_trait::async_trait]
impl Endpoint for MeterEndpoint {
    async fn invoke(
        &self,
        inv: &ikigai_core::Invocation<'_>,
    ) -> ikigai_core::Result<ikigai_core::Representation> {
        let query = (inv.request.target.as_str() == "urn:iki:store:graph-select")
            .then(|| inv.inline_str("query").ok().map(str::to_string))
            .flatten();
        let start = Instant::now();
        let result = self.inner.invoke(inv).await;
        if let Some(query) = query {
            self.samples
                .lock()
                .unwrap()
                .push((kind_of(&query), start.elapsed(), query));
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

// ------------------------------------------------------------------- the steps

/// `next`'s pipeline, step by step, with a timer around each: run in place of the ledger's
/// `next` endpoint when `steps` is set, so it has a real invocation and store client.
struct Steps {
    inner: Arc<dyn Space>,
    on: Arc<AtomicBool>,
    out: Arc<Mutex<Vec<(String, Duration)>>>,
    samples: Samples,
}
struct StepsEndpoint {
    inner: Arc<dyn Endpoint>,
    on: Arc<AtomicBool>,
    out: Arc<Mutex<Vec<(String, Duration)>>>,
    samples: Samples,
}
impl Space for Steps {
    fn resolve(
        &self,
        request: &ikigai_core::Request,
        scope: &ikigai_core::Scope,
    ) -> ikigai_core::Resolution {
        let (on, out, samples) = (self.on.clone(), self.out.clone(), self.samples.clone());
        self.inner
            .resolve(request, scope)
            .map_endpoint(move |inner| {
                Arc::new(StepsEndpoint {
                    inner,
                    on,
                    out,
                    samples,
                }) as _
            })
    }
}
impl StepsEndpoint {
    fn selects_since(&self, from: usize) -> Duration {
        self.samples.lock().unwrap()[from..]
            .iter()
            .map(|(_, d, _)| *d)
            .sum()
    }
    fn mark(&self) -> usize {
        self.samples.lock().unwrap().len()
    }
}
#[async_trait::async_trait]
impl Endpoint for StepsEndpoint {
    async fn invoke(
        &self,
        inv: &ikigai_core::Invocation<'_>,
    ) -> ikigai_core::Result<ikigai_core::Representation> {
        use ikigai_ledger::{model, select, sparql::StoreClient, Ledger};
        if !(self.on.load(Ordering::SeqCst) && inv.request.target.as_str() == "urn:iki:ledger:next")
        {
            return self.inner.invoke(inv).await;
        }
        let client = StoreClient::new(inv, Ledger::default());
        let now = 1_789_430_400_000u64;
        let mut filter = model::Filter::default();
        filter.status = model::Status::Open;
        let mut out = Vec::new();
        // 1. The readiness read and its three scans, then decoding (JSON rows → items).
        let mark = self.mark();
        let start = Instant::now();
        let open = model::load_open_for_readiness(&client).await?;
        let load = start.elapsed();
        let decoding = load.saturating_sub(self.selects_since(mark));
        out.push((format!("load {} open items (whole)", open.len()), load));
        out.push(("  of which decoding, in the ledger".into(), decoding));
        drop(open);
        // 2. The whole ready set: the load again, mirrors, blocks graph, cycle, leverage,
        //    partition. Its Rust part is the call less its SELECTs less the decoding above.
        let mark = self.mark();
        let start = Instant::now();
        let set = select::ready_at(&client, &filter, now).await?;
        let ready = start.elapsed();
        let selects = self.selects_since(mark);
        out.push(("ready set (whole)".into(), ready));
        out.push((
            "  blocks graph, cycle check, leverage and partition".into(),
            ready.saturating_sub(selects + decoding),
        ));
        // 3. Ranking.
        let policy = ikigai_ledger::policy::PriorityRecency;
        let start = Instant::now();
        let mut selection = select::rank(&Ledger::default(), set, &policy, now, 3);
        out.push(("rank (priority-recency)".into(), start.elapsed()));
        // 4. The three ranked items, reloaded whole.
        let start = Instant::now();
        select::complete(&client, &mut selection).await?;
        out.push(("complete the 3 ranked items".into(), start.elapsed()));
        // 5. Rendering the plain face.
        let start = Instant::now();
        let text = selection.plain();
        out.push((
            format!("render plain ({} bytes)", text.len()),
            start.elapsed(),
        ));
        *self.out.lock().unwrap() = out;
        Ok(ikigai_core::Representation::new(
            ikigai_core::ReprType::new("text/plain"),
            text.into_bytes(),
        ))
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn describe(&self) -> ikigai_core::Description {
        self.inner.describe()
    }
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

struct Bench {
    kernel: Kernel,
    samples: Samples,
    steps: Arc<AtomicBool>,
    out: Arc<Mutex<Vec<(String, Duration)>>>,
}

fn bench(store: &ikigai_store::DurableStore, cached: bool) -> Bench {
    let samples: Samples = Arc::new(Mutex::new(Vec::new()));
    let steps = Arc::new(AtomicBool::new(false));
    let out = Arc::new(Mutex::new(Vec::new()));
    // A 60 s budget, so a slow call is timed rather than refused at the operator's 15 s.
    let budget = ikigai_store::TimeBudget::new(Duration::from_secs(60))
        .with_ceiling(Duration::from_secs(60));
    let space = Fallback::new(vec![
        Arc::new(Meter {
            inner: Arc::new(ikigai_store::space(store.clone().with_time_budget(budget))),
            samples: samples.clone(),
        }) as Arc<dyn Space>,
        Arc::new(Steps {
            inner: Arc::new(ikigai_ledger::space()),
            on: steps.clone(),
            out: out.clone(),
            samples: samples.clone(),
        }) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default()));
    let kernel = if cached {
        kernel
    } else {
        kernel.with_cache_policy(Arc::new(NoCache))
    };
    Bench {
        kernel,
        samples,
        steps,
        out,
    }
}

fn open_store(name: &str) -> (ikigai_store::DurableStore, std::path::PathBuf) {
    let path = std::path::PathBuf::from(format!("target/next-profile-{name}"));
    let _ = std::fs::remove_dir_all(&path);
    (ikigai_store::DurableStore::open(&path).unwrap(), path)
}

fn populated(name: &str, shape: &Shape) -> (ikigai_store::DurableStore, std::path::PathBuf) {
    let (store, path) = open_store(name);
    let kernel = kernel_over(store.clone());
    let start = Instant::now();
    fill(&kernel, shape);
    eprintln!("filled {name} in {:?}", start.elapsed());
    (store, path)
}

/// A write to the ledger's graph that changes nothing `next` reads: it cuts the cached answer.
fn touch(kernel: &Kernel, n: usize) {
    sink(
        kernel,
        "urn:iki:store:graph-update",
        &[
            ("graph", G),
            (
                "content",
                &format!("INSERT DATA {{ GRAPH <{G}> {{ <urn:next-profile:touch> <urn:next-profile:n> {n} }} }}"),
            ),
        ],
    );
}

fn ms(d: Duration) -> String {
    format!("{:.1}", d.as_secs_f64() * 1000.0)
}

/// Cold (median of `runs`, each after a write) and warm, for one request.
fn cold_warm(b: &Bench, args: &[(&str, &str)], runs: usize) -> (Duration, Duration, usize) {
    let mut cold = Vec::new();
    let mut bytes = 0;
    for run in 0..runs {
        touch(&b.kernel, run);
        let start = Instant::now();
        let answer = try_verb(&b.kernel, Verb::Source, "urn:iki:ledger:next", args)
            .unwrap_or_else(|e| panic!("next {args:?}: {e}"));
        cold.push(start.elapsed());
        bytes = answer.len();
    }
    let start = Instant::now();
    try_verb(&b.kernel, Verb::Source, "urn:iki:ledger:next", args).unwrap();
    let warm = start.elapsed();
    cold.sort();
    (cold[cold.len() / 2], warm, bytes)
}

fn sizes(var: &str, default: &[usize]) -> Vec<usize> {
    std::env::var(var)
        .ok()
        .map(|s| s.split(',').map(|n| n.trim().parse().unwrap()).collect())
        .unwrap_or_else(|| default.to_vec())
}

const FACES: [(&str, &[(&str, &str)]); 3] = [
    ("plain", &[]),
    ("json", &[("as", "application/json")]),
    (
        "json omit",
        &[
            ("as", "application/json"),
            ("omit", "body,comments,attribution"),
            ("comments", "none"),
        ],
    ),
];

#[test]
#[ignore]
fn next_by_size() {
    println!("| open items | face | cold ms (median of 3) | warm ms | answer bytes |");
    println!("|---:|---|---:|---:|---:|");
    for n in sizes("NEXT_PROFILE_SIZES", &[1000, 5000, 20000, 50000]) {
        let (store, path) = populated(&format!("size-{n}"), &Shape::queue(n));
        let b = bench(&store, true);
        for (face, args) in FACES {
            let runs = if n >= 20000 && face != "plain" { 1 } else { 3 };
            let (cold, warm, bytes) = cold_warm(&b, args, runs);
            println!("| {n} | {face} | {} | {} | {bytes} |", ms(cold), ms(warm));
        }
        drop(b);
        drop(store);
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
#[ignore]
fn next_steps() {
    let n = *sizes("NEXT_PROFILE_SIZES", &[50000]).last().unwrap();
    let (store, path) = populated(&format!("steps-{n}"), &Shape::queue(n));
    let b = bench(&store, false);
    // The whole call first, each SELECT by kind.
    for run in 0..2 {
        b.samples.lock().unwrap().clear();
        let start = Instant::now();
        source(&b.kernel, "urn:iki:ledger:next", &[]);
        let total = start.elapsed();
        let samples = b.samples.lock().unwrap();
        println!(
            "\nrun {run}: whole plain `next` at {n} open items: {} ms",
            ms(total)
        );
        println!("| SELECT | rows-independent ms |");
        println!("|---|---:|");
        for (kind, d, query) in samples.iter() {
            println!("| {kind} | {} |", ms(*d));
            if run == 0 && std::env::var("NEXT_PROFILE_SPARQL").is_ok() {
                println!("```sparql\n{query}\n```");
            }
        }
        let selects: Duration = samples.iter().map(|(_, d, _)| *d).sum();
        println!("| (all SELECTs) | {} |", ms(selects));
        println!("| (the rest, in the ledger) | {} |", ms(total - selects));
    }
    // Then the steps, in place of the endpoint.
    b.steps.store(true, Ordering::SeqCst);
    for run in 0..2 {
        b.samples.lock().unwrap().clear();
        source(&b.kernel, "urn:iki:ledger:next", &[]);
        println!("\nrun {run}: steps at {n} open items");
        println!("| step | ms |");
        println!("|---|---:|");
        for (step, d) in b.out.lock().unwrap().iter() {
            println!("| {step} | {} |", ms(*d));
        }
    }
    drop(b);
    drop(store);
    std::fs::remove_dir_all(path).unwrap();
}

/// A request's arguments.
type Args = &'static [(&'static str, &'static str)];

#[test]
#[ignore]
fn next_by_shape() {
    let n = *sizes("NEXT_PROFILE_SHAPE_SIZE", &[20000]).last().unwrap();
    let base = Shape::queue(n);
    let shapes: Vec<(&str, Shape, Args)> = vec![
        ("queue (base)", base, &[]),
        (
            "no closed history",
            Shape {
                closed_per_open: 0,
                ..base
            },
            &[],
        ),
        (
            "4 closed per open",
            Shape {
                closed_per_open: 4,
                ..base
            },
            &[],
        ),
        ("nothing claimed", Shape { claimed: 0, ..base }, &[]),
        (
            "90% claimed",
            Shape {
                claimed: 90,
                ..base
            },
            &[],
        ),
        (
            "90% claimed, all expired",
            Shape {
                claimed: 90,
                expired: 100,
                ..base
            },
            &[],
        ),
        ("no blocks edges", Shape { blocks: 0, ..base }, &[]),
        (
            "50% block the next (chains)",
            Shape { blocks: 50, ..base },
            &[],
        ),
        (
            "waiters on 100% of claimed",
            Shape {
                waiting: 100,
                ..base
            },
            &[],
        ),
        (
            "5 comments per item",
            Shape {
                comments: 5,
                ..base
            },
            &[],
        ),
        ("base, labels=gpu", base, &[("labels", "gpu")]),
        ("base, without=gpu", base, &[("without", "gpu")]),
    ];
    println!("\n{n} open items");
    println!("| shape | plain cold ms (median of 3) | plain warm ms | answer bytes |");
    println!("|---|---:|---:|---:|");
    let only = std::env::var("NEXT_PROFILE_SHAPES").ok();
    for (name, shape, args) in shapes {
        if only
            .as_deref()
            .is_some_and(|only| !only.split(',').any(|o| name.contains(o)))
        {
            continue;
        }
        let (store, path) = populated(&format!("shape-{n}"), &shape);
        let b = bench(&store, true);
        let (cold, warm, bytes) = cold_warm(&b, args, 3);
        println!("| {name} | {} | {} | {bytes} |", ms(cold), ms(warm));
        drop(b);
        drop(store);
        std::fs::remove_dir_all(path).unwrap();
    }
}

/// The readiness SELECT and the label scan, as `next` sends them and with one change each,
/// straight at the store door, over a queue with `NEXT_PROFILE_CLOSED` (default 4) closed
/// items per open one. Each variant's rows are compared with the original's, as a multiset.
#[test]
#[ignore]
fn next_query_variants() {
    let n = *sizes("NEXT_PROFILE_SHAPE_SIZE", &[20000]).last().unwrap();
    let closed = std::env::var("NEXT_PROFILE_CLOSED")
        .map(|c| c.parse().unwrap())
        .unwrap_or(4);
    let shape = Shape {
        closed_per_open: closed,
        offered: 1,
        ..Shape::queue(n)
    };
    let (store, path) = populated(&format!("variants-{n}"), &shape);
    let b = bench(&store, false);
    // The label read in its 0.28.6 form, which the variants below are written over.
    ikigai_ledger::model::set_label_read_for_tests(Some(ikigai_ledger::model::LabelRead::Scan));
    source(&b.kernel, "urn:iki:ledger:next", &[]);
    ikigai_ledger::model::set_label_read_for_tests(None);
    let sent: Vec<(String, String)> = b
        .samples
        .lock()
        .unwrap()
        .iter()
        .map(|(kind, _, query)| (kind.clone(), query.clone()))
        .collect();
    let readiness = sent
        .iter()
        .find(|(k, _)| k == "readiness")
        .unwrap()
        .1
        .clone();
    let label = sent
        .iter()
        .find(|(k, _)| k == "scan label")
        .unwrap()
        .1
        .clone();
    let (offers_old, offers_new) = offers_forms(&sent);
    let open = format!("<{NS}status> <{NS}open>");
    let exists = format!("FILTER EXISTS {{ ?item {open} }}");
    // Each query in its 0.27.6 form and in this branch's, whichever of the two was sent.
    let sub = "SELECT ?item ?number ?title ?status WHERE { ";
    let bound = format!("{sub}?item {open} . ");
    let readiness_old = if readiness.contains(&exists) {
        readiness.clone()
    } else {
        readiness.replace(&bound, sub).replacen(
            "?status .\n }",
            &format!("?status .\n {exists} }}"),
            1,
        )
    };
    let readiness_new = readiness_old
        .replace(&format!(" {exists}"), "")
        .replace(sub, &bound);
    let scan = format!("<{NS}label> ?o .");
    let label_new = format!("{scan} ?item {open} .");
    let label_old = label.replace(&label_new, &scan);
    let label_new = label_old.replace(&scan, &label_new);
    let about = sent
        .iter()
        .find(|(k, _)| k == "scan about")
        .unwrap()
        .1
        .clone();
    let about_scan = format!("<{NS}about> ?o .");
    let about_open = about.replace(&about_scan, &format!("{about_scan} ?item {open} ."));
    let variants: Vec<(&str, String)> = vec![
        ("readiness, 0.27.6", readiness_old.clone()),
        ("readiness, open bound first", readiness_new),
        (
            "readiness, 0.27.6 without ORDER BY",
            readiness_old[..readiness_old.find(" ORDER BY").unwrap()].to_string(),
        ),
        ("label scan, 0.27.6", label_old),
        ("label scan, open subjects only", label_new),
        ("about scan, 0.27.6", about),
        ("about scan, open subjects only", about_open),
        ("offers, 0.27.6", offers_old),
        ("offers, open as a filter", offers_new),
    ];
    println!("\n{n} open items, {closed} closed per open");
    println!("| query | ms (median of 3) | rows | same rows as 0.27.6 |");
    println!("|---|---:|---:|---|");
    let rows = |answer: &str| {
        let json: serde_json::Value = serde_json::from_str(answer).unwrap();
        let mut rows: Vec<String> = json["results"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.to_string())
            .collect();
        rows.sort();
        rows
    };
    let mut reference: Option<Vec<String>> = None;
    for (name, query) in variants {
        let mut times = Vec::new();
        let mut answer = String::new();
        for run in 0..3 {
            touch(&b.kernel, run);
            let start = Instant::now();
            answer = try_verb(
                &b.kernel,
                Verb::Source,
                "urn:iki:store:graph-select",
                &[("graph", G), ("query", &query)],
            )
            .unwrap();
            times.push(start.elapsed());
        }
        times.sort();
        let got = rows(&answer);
        if name.ends_with("0.27.6") {
            reference = Some(got.clone());
        }
        let same = reference.as_ref() == Some(&got);
        println!("| {name} | {} | {} | {same} |", ms(times[1]), got.len());
        if name.starts_with("offers") {
            assert!(same, "{name}: not the rows the 0.27.6 form returns");
            assert_eq!(got.len(), expected_offers(&shape), "{name}");
        }
        if std::env::var("NEXT_PROFILE_SPARQL").is_ok() {
            println!("```sparql\n{query}\n```");
        }
    }
    drop(b);
    drop(store);
    std::fs::remove_dir_all(path).unwrap();
}

/// The standing-offers SELECT `next` sent, in its 0.27.6 form (open joined to the union) and
/// in this branch's (open as a `FILTER EXISTS`), whichever of the two was sent.
fn offers_forms(sent: &[(String, String)]) -> (String, String) {
    let offers = &sent.iter().find(|(k, _)| k == "offers").unwrap().1;
    let exists = format!("FILTER EXISTS {{ ?item <{NS}status> <{NS}open> }}");
    let joined = format!("?item <{NS}status> <{NS}open> .");
    let old = offers.replace(&exists, &joined);
    let new = old.replace(&joined, &exists);
    assert_ne!(old, new, "the offers query has neither form:\n{offers}");
    (old, new)
}

/// The free open items the fixture gives a recorded offer or a live place: what the offers
/// SELECT must return. Closed items, claimed items and items with only an expired place are
/// left out.
fn expected_offers(shape: &Shape) -> usize {
    let closed = shape.open * shape.closed_per_open;
    (closed + 1..=closed + shape.open)
        .filter(|&k| !pct(k, shape.claimed, 1))
        .filter(|&k| offered(k, shape.offered, 6) || offered(k, shape.offered, 7))
        .count()
}

/// The item IRIs a SELECT returns, sorted.
fn selected_items(kernel: &Kernel, query: &str) -> Vec<String> {
    let answer = try_verb(
        kernel,
        Verb::Source,
        "urn:iki:store:graph-select",
        &[("graph", G), ("query", query)],
    )
    .unwrap();
    let json: serde_json::Value = serde_json::from_str(&answer).unwrap();
    let mut items: Vec<String> = json["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["item"]["value"].as_str().unwrap().to_string())
        .collect();
    items.sort();
    items
}

/// The narrow fix keeps the offers SELECT's rows (ledger #5009), in the default test run: a
/// small queue where offers and places sit on free open items, claimed items and closed
/// items, and expired places on others. Both forms return exactly the free open items with
/// an offer or a live place.
#[test]
fn offers_query_forms_agree() {
    let shape = Shape {
        offered: 10,
        ..Shape::queue(300)
    };
    let closed = shape.open * shape.closed_per_open;
    let all = 1..=closed + shape.open;
    let open = closed + 1..=closed + shape.open;
    // The fixture covers each case the filter must decide.
    assert!(
        all.clone()
            .any(|k| k <= closed && offered(k, shape.offered, 6)),
        "a closed offered item"
    );
    assert!(
        open.clone()
            .any(|k| pct(k, shape.claimed, 1) && offered(k, shape.offered, 6)),
        "a claimed offered item"
    );
    assert!(
        open.clone()
            .any(|k| !pct(k, shape.claimed, 1) && offered(k, shape.offered, 6)),
        "a free offered item"
    );
    assert!(
        open.clone()
            .any(|k| !pct(k, shape.claimed, 1) && offered(k, shape.offered, 7)),
        "a free item with a live place"
    );
    assert!(
        open.clone().any(|k| !pct(k, shape.claimed, 1)
            && offered(k, shape.offered, 8)
            && !offered(k, shape.offered, 6)
            && !offered(k, shape.offered, 7)),
        "a free item with only an expired place"
    );
    let (store, path) = populated("offers-agree", &shape);
    let b = bench(&store, false);
    source(&b.kernel, "urn:iki:ledger:next", &[]);
    let sent: Vec<(String, String)> = b
        .samples
        .lock()
        .unwrap()
        .iter()
        .map(|(kind, _, query)| (kind.clone(), query.clone()))
        .collect();
    let (old, new) = offers_forms(&sent);
    let before = selected_items(&b.kernel, &old);
    let after = selected_items(&b.kernel, &new);
    let want: Vec<String> = open
        .filter(|&k| !pct(k, shape.claimed, 1))
        .filter(|&k| offered(k, shape.offered, 6) || offered(k, shape.offered, 7))
        .map(item)
        .collect();
    assert_eq!(want.len(), expected_offers(&shape));
    assert!(!want.is_empty());
    assert_eq!(before, want, "the 0.27.6 form");
    assert_eq!(after, want, "this branch's form");
    drop(b);
    drop(store);
    std::fs::remove_dir_all(path).unwrap();
}

/// `next` under a steady write rate, as a busy queue sees it: one thread writes to the ledger's
/// graph every `NEXT_PROFILE_WRITE_MS` (default 200 ms, five writes a second), and four
/// readers call plain `next` in a loop for 20 s. A write cuts the cached answer, and an answer
/// a write cut while it was being computed is not cached at all (`cut-in-flight`), so once a
/// cold `next` takes longer than the gap between writes, nearly every call is cold.
#[test]
#[ignore]
fn next_under_writes() {
    let every: u64 = std::env::var("NEXT_PROFILE_WRITE_MS")
        .map(|c| c.parse().unwrap())
        .unwrap_or(200);
    println!("\nwrites every {every} ms, 4 readers, 20 s");
    println!("| open items | calls | median ms | p90 ms | max ms | calls under 5 ms |");
    println!("|---:|---:|---:|---:|---:|---:|");
    for n in sizes("NEXT_PROFILE_SIZES", &[1000, 5000, 20000]) {
        let (store, path) = populated(&format!("writes-{n}"), &Shape::queue(n));
        let b = Arc::new(bench(&store, true));
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (b, stop) = (b.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut i = 0;
                while !stop.load(Ordering::SeqCst) {
                    touch(&b.kernel, i);
                    i += 1;
                    std::thread::sleep(Duration::from_millis(every));
                }
            })
        };
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let (b, stop) = (b.clone(), stop.clone());
                std::thread::spawn(move || {
                    let mut times = Vec::new();
                    while !stop.load(Ordering::SeqCst) {
                        let start = Instant::now();
                        try_verb(&b.kernel, Verb::Source, "urn:iki:ledger:next", &[]).unwrap();
                        times.push(start.elapsed());
                    }
                    times
                })
            })
            .collect();
        std::thread::sleep(Duration::from_secs(20));
        stop.store(true, Ordering::SeqCst);
        writer.join().unwrap();
        let mut times: Vec<Duration> = readers
            .into_iter()
            .flat_map(|r| r.join().unwrap())
            .collect();
        times.sort();
        let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
        let fast = times
            .iter()
            .filter(|t| **t < Duration::from_millis(5))
            .count();
        println!(
            "| {n} | {} | {} | {} | {} | {fast} |",
            times.len(),
            ms(at(0.5)),
            ms(at(0.9)),
            ms(*times.last().unwrap())
        );
        drop(b);
        drop(store);
        std::fs::remove_dir_all(path).unwrap();
    }
}

/// Narrowed `next` (ledger #5111), cold (median of 3 after a write) and warm, plain and JSON,
/// `limit=0`, over filters admitting one item, fixed counts (500 to 2,000 items) and shares
/// (1% to a third) of the open items.
///
/// Every filter is timed under the `shipped` read: whatever this build does (at 0.27.8, the
/// whole-ledger read; here, the cutoff). Under the `test-hooks` feature (this crate's own tests
/// have it; 0.27.8 has no such feature, so this same file compiles and runs there) a filter
/// admitting at most `NEXT_PROFILE_FORCE_MAX` items (default 2,000) is also timed with each
/// read forced, `whole` and `narrowed`, and the two must answer alike.
///
/// `NEXT_PROFILE_SIZES` and `NEXT_PROFILE_CLOSED` (default 1) choose the ledgers;
/// `NEXT_PROFILE_OPERATOR=1` adds the operator's queue: 537 open items of which one is the
/// rare kind, about 12,900 closed; `NEXT_PROFILE_ONLY_OPERATOR=1` runs only that.
#[test]
#[ignore]
fn next_narrowed() {
    let closed: usize = std::env::var("NEXT_PROFILE_CLOSED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let force_max: usize = std::env::var("NEXT_PROFILE_FORCE_MAX")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2000);
    type Case = (String, Shape, Vec<(String, usize, Vec<(String, String)>)>);
    let mut cases: Vec<Case> = Vec::new();
    if std::env::var("NEXT_PROFILE_OPERATOR").is_ok()
        || std::env::var("NEXT_PROFILE_ONLY_OPERATOR").is_ok()
    {
        cases.push((
            "operator: 537 open, ~12,900 closed".into(),
            Shape {
                rare: true,
                closed_per_open: 24,
                ..Shape::queue(537)
            },
            vec![(
                "kind=Rare".into(),
                1,
                vec![
                    ("kind".into(), "urn:example:ledger:Rare".into()),
                    ("limit".into(), "0".into()),
                ],
            )],
        ));
    }
    if std::env::var("NEXT_PROFILE_ONLY_OPERATOR").is_err() {
        for n in sizes("NEXT_PROFILE_SIZES", &[5000, 20000]) {
            let mut filters = vec![("one item".to_string(), 1, "s0".to_string())];
            for count in COUNTS.into_iter().filter(|c| *c <= n) {
                filters.push((format!("{count} items"), count, format!("n{count}")));
            }
            for (share, every, label) in [
                ("1%", 100, "s1"),
                ("5%", 20, "s5"),
                ("10%", 10, "s10"),
                ("20%", 5, "s20"),
                ("33%", 3, "gpu"),
            ] {
                filters.push((share.to_string(), n / every, label.to_string()));
            }
            cases.push((
                format!("{n} open, {closed} closed per open"),
                Shape {
                    closed_per_open: closed,
                    ..Shape::queue(n)
                },
                filters
                    .into_iter()
                    .map(|(name, admits, label)| {
                        (
                            format!("{name} ({admits})"),
                            admits,
                            vec![("labels".into(), label), ("limit".into(), "0".into())],
                        )
                    })
                    .collect(),
            ));
        }
    }
    println!("| shape | filter (admits) | face | read | cold ms (median of 3) | warm ms | answer bytes |");
    println!("|---|---|---|---|---:|---:|---:|");
    // `NEXT_PROFILE_ONLY_FILTERS='1000 items,5% ('` times only the filters whose names (as
    // printed, for example "1000 items (1000)" and "5% (1000)") contain one of the
    // comma-separated words: a re-timing of single rows, in one pass.
    let only: Option<Vec<String>> = std::env::var("NEXT_PROFILE_ONLY_FILTERS")
        .ok()
        .map(|v| v.split(',').map(str::to_string).collect());
    for (name, shape, filters) in cases {
        let filters: Vec<_> = filters
            .into_iter()
            .filter(|(f, _, _)| {
                only.as_ref()
                    .is_none_or(|o| o.iter().any(|w| f.contains(w.as_str())))
            })
            .collect();
        let (store, path) = populated("narrowed", &shape);
        let b = bench(&store, true);
        for (filter, admits, args) in filters {
            for (face, extra) in [
                ("plain", &[][..]),
                ("json", &[("as", "application/json")][..]),
            ] {
                let mut all: Vec<(&str, &str)> =
                    args.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                all.extend_from_slice(extra);
                // The shipped read always; under `test-hooks`, each forced read too.
                let forced: &[(&str, Option<usize>)] =
                    if cfg!(feature = "test-hooks") && admits <= force_max {
                        &[("whole", Some(0)), ("narrowed", Some(usize::MAX - 1))]
                    } else {
                        &[]
                    };
                let reads = std::iter::once(("shipped", None)).chain(forced.iter().copied());
                let mut sizes = Vec::new();
                for (read, _cutoff) in reads {
                    #[cfg(feature = "test-hooks")]
                    ikigai_ledger::select::test_hooks::set_cutoff_for_tests(_cutoff);
                    let (cold, warm, bytes) = cold_warm(&b, &all, 3);
                    sizes.push(bytes);
                    println!(
                        "| {name} | {filter} | {face} | {read} | {} | {} | {bytes} |",
                        ms(cold),
                        ms(warm)
                    );
                }
                assert!(
                    sizes.windows(2).all(|w| w[0] == w[1]),
                    "the reads answer alike"
                );
            }
        }
        #[cfg(feature = "test-hooks")]
        ikigai_ledger::select::test_hooks::set_cutoff_for_tests(None);
        drop(b);
        drop(store);
        std::fs::remove_dir_all(path).unwrap();
    }
}

/// Ledger #5112: what starting the readiness read from the open items saves. Times a cold
/// `next` with no filter (plain face) and a cold `urn:iki:ledger:ledgers` (the list of
/// ledgers, which runs the readiness read for each ledger) after a write, at 20,000 open
/// items with one and with four closed for each, and at the operator's queue (537 open,
/// 24 closed for each: 12,888), where `next kind=<the rare class> limit=0` is timed too.
///
/// The stores are kept under `NEXT_PROFILE_DIR` (an absolute path) between runs, so that two
/// builds (main and a branch) time the same files in turns. `NEXT_PROFILE_RUNS` (default 3)
/// cold calls per request per run; each prints a `SAMPLE` line for the caller to aggregate.
/// A label, the resource and its arguments.
type Timed<'a> = (&'a str, &'a str, Vec<(&'a str, &'a str)>);

#[test]
#[ignore]
fn next_open_lead() {
    let dir = std::env::var("NEXT_PROFILE_DIR").expect("NEXT_PROFILE_DIR");
    let runs: usize = std::env::var("NEXT_PROFILE_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);
    let only = std::env::var("NEXT_PROFILE_SHAPES").ok();
    let cases = [
        ("20000x1", Shape::queue(20000)),
        (
            "20000x4",
            Shape {
                closed_per_open: 4,
                ..Shape::queue(20000)
            },
        ),
        (
            "operator",
            Shape {
                rare: true,
                closed_per_open: 24,
                ..Shape::queue(537)
            },
        ),
    ];
    for (name, shape) in cases {
        if only
            .as_deref()
            .is_some_and(|o| !o.split(',').any(|w| w == name))
        {
            continue;
        }
        let path = std::path::PathBuf::from(format!("{dir}/{name}"));
        let marker = path.join("filled-by-next-open-lead");
        let fresh = !marker.exists();
        if fresh {
            let _ = std::fs::remove_dir_all(&path);
        }
        let store = ikigai_store::DurableStore::open(&path).unwrap();
        if fresh {
            let start = Instant::now();
            fill(&kernel_over(store.clone()), &shape);
            std::fs::write(&marker, "").unwrap();
            eprintln!("filled {name} in {:?}", start.elapsed());
        }
        let b = bench(&store, true);
        let mut requests: Vec<Timed> = vec![("next", "urn:iki:ledger:next", vec![])];
        if shape.rare {
            requests.push((
                "next kind=Rare limit=0",
                "urn:iki:ledger:next",
                vec![("kind", "urn:example:ledger:Rare"), ("limit", "0")],
            ));
        }
        requests.push(("ledgers", "urn:iki:ledger:ledgers", vec![]));
        // One untimed call each, so the first sample is not the process's first read.
        for (_, resource, args) in &requests {
            touch(&b.kernel, 0);
            try_verb(&b.kernel, Verb::Source, resource, args).unwrap();
        }
        for run in 0..runs {
            for (label, resource, args) in &requests {
                touch(&b.kernel, run + 1);
                let start = Instant::now();
                try_verb(&b.kernel, Verb::Source, resource, args)
                    .unwrap_or_else(|e| panic!("{label}: {e}"));
                println!("SAMPLE\t{name}\t{label}\t{}", ms(start.elapsed()));
            }
        }
    }
}

/// Ledger #5113: a cold `next` with no filter, with each form of the label read
/// (`ikigai_ledger::model::LabelRead`) in turns, in one build, over stores kept under
/// `NEXT_PROFILE_DIR`: 20,000 open items with 0, 1 and 4 closed for each, and the operator's
/// queue (537 open, 12,888 closed). `NEXT_PROFILE_RUNS` (default 3) rounds; each round times one
/// cold call per form, in turn, and prints a `SAMPLE` line. Every form must answer the same
/// bytes.
#[test]
#[ignore]
fn next_label_read() {
    use ikigai_ledger::model::{set_label_read_for_tests, LabelRead};
    let dir = std::env::var("NEXT_PROFILE_DIR").expect("NEXT_PROFILE_DIR");
    let runs: usize = std::env::var("NEXT_PROFILE_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);
    let only = std::env::var("NEXT_PROFILE_SHAPES").ok();
    let with = |closed_per_open| Shape {
        closed_per_open,
        ..Shape::queue(20000)
    };
    let cases = [
        ("20000x0", with(0)),
        ("20000x1", with(1)),
        ("20000x4", with(4)),
        (
            "operator",
            Shape {
                rare: true,
                closed_per_open: 24,
                ..Shape::queue(537)
            },
        ),
    ];
    let forms = [
        ("scan", LabelRead::Scan),
        ("join", LabelRead::Join),
        ("exists", LabelRead::Exists),
        ("values", LabelRead::Values),
    ];
    for (name, shape) in cases {
        if only
            .as_deref()
            .is_some_and(|o| !o.split(',').any(|w| w == name))
        {
            continue;
        }
        let path = std::path::PathBuf::from(format!("{dir}/{name}"));
        let marker = path.join("filled-by-next-label-read");
        let fresh = !marker.exists();
        if fresh {
            let _ = std::fs::remove_dir_all(&path);
        }
        let store = ikigai_store::DurableStore::open(&path).unwrap();
        if fresh {
            let start = Instant::now();
            fill(&kernel_over(store.clone()), &shape);
            std::fs::write(&marker, "").unwrap();
            eprintln!("filled {name} in {:?}", start.elapsed());
        }
        let b = bench(&store, true);
        let mut reference: Option<String> = None;
        for (form, read) in forms {
            set_label_read_for_tests(Some(read));
            touch(&b.kernel, 0);
            let mark = b.samples.lock().unwrap().len();
            let answer = try_verb(&b.kernel, Verb::Source, "urn:iki:ledger:next", &[]).unwrap();
            let label_queries = b.samples.lock().unwrap()[mark..]
                .iter()
                .filter(|(kind, _, _)| kind == "scan label")
                .count();
            eprintln!("{name} {form}: {label_queries} label queries");
            match &reference {
                None => reference = Some(answer),
                Some(want) => assert_eq!(want, &answer, "{name} {form}: another answer"),
            }
        }
        for run in 0..runs {
            for (form, read) in forms {
                set_label_read_for_tests(Some(read));
                touch(&b.kernel, run + 1);
                let mark = b.samples.lock().unwrap().len();
                let start = Instant::now();
                try_verb(&b.kernel, Verb::Source, "urn:iki:ledger:next", &[]).unwrap();
                let took = start.elapsed();
                let label: Duration = b.samples.lock().unwrap()[mark..]
                    .iter()
                    .filter(|(kind, _, _)| kind == "scan label")
                    .map(|(_, d, _)| *d)
                    .sum();
                println!("SAMPLE\t{name}\t{form}\t{}\t{}", ms(took), ms(label));
            }
        }
        set_label_read_for_tests(None);
    }
}

/// Ledger #5179. Compare cold plain reads of the same ten children among 10,000 open items.
#[test]
#[ignore]
fn next_by_parent() {
    use ikigai_ledger::select::test_hooks::filtered_reads_for_tests;

    let path = std::env::temp_dir().join(format!("next-parent-{}", std::process::id()));
    let store = ikigai_store::DurableStore::open(&path).unwrap();
    let kernel = kernel_over(store);
    fill(
        &kernel,
        &Shape {
            closed_per_open: 0,
            ..Shape::queue(10_000)
        },
    );
    let links: String = (2..=11)
        .map(|k| format!("<{}> <{NS}parent> <{}> .\n", item(k), item(1)))
        .collect();
    sink(
        &kernel,
        "urn:iki:store:graph-update",
        &[
            ("graph", G),
            (
                "content",
                &format!("INSERT DATA {{ GRAPH <{G}> {{ {links} }} }}"),
            ),
        ],
    );
    assert_eq!(
        source(&kernel, "urn:iki:ledger:count", &[("parent", "1")]),
        "10\n"
    );

    let (narrow, wide) = filtered_reads_for_tests();
    let mut times = [Vec::new(), Vec::new()];
    let endpoints = ["urn:iki:ledger:next", "urn:iki:ledger:items"];
    for run in 0..9 {
        for i in [run % 2, 1 - run % 2] {
            touch(&kernel, run * 2 + i);
            let start = Instant::now();
            source(&kernel, endpoints[i], &[("parent", "1"), ("limit", "0")]);
            times[i].push(start.elapsed());
        }
    }
    assert_eq!(filtered_reads_for_tests(), (narrow + 9, wide));
    for (endpoint, mut samples) in endpoints.into_iter().zip(times) {
        samples.sort();
        println!("{endpoint} parent=1 limit=0 median {:?}", samples[4]);
    }
    drop(kernel);
    std::fs::remove_dir_all(path).unwrap();
}
