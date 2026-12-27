//! What the grace after an answer (ledger #5301) COSTS `items`, `next`, `stalled` and the doctor
//! over 3,000 items. A measurement, not a check: `#[ignore]`d, so the gates never pay for it.
//! Run it by hand:
//!
//! ```text
//! cargo test --test question_grace_cost -- --ignored --nocapture
//! ```
//!
//! Over a kernel that caches nothing, so every read is the cold read a consumer pays after a
//! write. One item in eleven is claimed on a 30-minute lease; half of those leases ran out, and
//! one in three of the run-out claims had a question answered at its epoch, a third of them
//! inside the grace. Every item also carries an old answered question and six comments: a
//! read that searches all of them for each run-out claim shows here. The same graph is
//! loaded before and after the change.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use ikigai_core::{CachePolicy, EntryFacts, Fallback, Kernel, Space};
use ikigai_store::DurableStore;

use common::*;

const G: &str = "urn:iki:ledger:graph:default";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
const DC: &str = "http://purl.org/dc/terms/";

struct NoCache;

impl CachePolicy for NoCache {
    fn admit(&self, _candidate: &EntryFacts<'_>) -> bool {
        false
    }

    fn victim(&self, _resident: &[EntryFacts<'_>]) -> Option<usize> {
        None
    }
}

fn uncached_kernel() -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(
            DurableStore::in_memory().expect("an in-memory store"),
        )) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
        .with_cache_policy(Arc::new(NoCache))
}

fn item(k: usize) -> String {
    format!("urn:iki:ledger:default:item:bulk{k:06}0000000000000")
}

/// The test clock starts at 2026-09-15T00:00:00Z: a lease that ended at 2026-09-14T23:00 has
/// run out, and an answer at 2026-09-14T23:50 on a 30-minute lease is still in its grace.
fn bulk(kernel: &Kernel, n: usize) {
    let dt = |s: &str| format!("\"{s}\"^^<{XSD}dateTime>");
    for start in (1..=n).step_by(60) {
        let mut data = String::new();
        for k in start..=(start + 59).min(n) {
            data.push_str(&format!(
                "<{}> a <{NS}Item>; <{NS}number> {k}; <{DC}title> \"step {k}\"; \
                 <{NS}status> <{NS}open>; <{NS}priority> {}; <{DC}created> {c}; \
                 <{DC}modified> {c}.\n",
                item(k),
                k % 5,
                c = dt("2026-09-01T00:00:00Z"),
            ));
            data.push_str(&format!(
                "<urn:bench:oq:{k}> a <{NS}Comment>; <{NS}onItem> <{i}>; <{NS}body> \"Which?\"; <{DC}created> {c}; <{NS}question> true; <{NS}questionEpoch> 7; <{NS}itemRevision> 1.\n\
                 <urn:bench:oa:{k}> a <{NS}Comment>; <{NS}onItem> <{i}>; <{NS}body> \"This.\"; <{DC}created> {c}; <{NS}answers> <urn:bench:oq:{k}>.\n",
                i = item(k), c = dt("2026-09-02T00:00:00Z")));
            for m in 0..6 {
                data.push_str(&format!("<urn:bench:c:{k}:{m}> a <{NS}Comment>; <{NS}onItem> <{i}>; <{NS}body> \"x\"; <{DC}created> {c}.\n", i = item(k), c = dt("2026-09-02T00:00:00Z")));
            }
            if k % 11 == 0 {
                let expired = k % 22 == 0;
                data.push_str(&format!(
                    "<{}> <{NS}claimedBy> \"worker\"; <{NS}claimEpoch> 1; \
                     <{NS}lease> \"PT30M\"^^<{XSD}duration>; <{NS}leaseExpires> {}.\n",
                    item(k),
                    dt(if expired {
                        "2026-09-14T23:00:00Z"
                    } else {
                        "2026-10-01T00:00:00Z"
                    }),
                ));
                if expired && k % 3 == 0 {
                    let answered = if k % 9 == 0 {
                        "2026-09-14T23:50:00Z"
                    } else {
                        "2026-09-14T22:00:00Z"
                    };
                    data.push_str(&format!(
                        "<urn:bench:q:{k}> a <{NS}Comment>; <{NS}onItem> <{i}>; \
                         <{NS}body> \"Which?\"; <{DC}created> {q}; <{NS}question> true; \
                         <{NS}questionEpoch> 1; <{NS}itemRevision> 1.\n\
                         <urn:bench:a:{k}> a <{NS}Comment>; <{NS}onItem> <{i}>; \
                         <{NS}body> \"This one.\"; <{DC}created> {a}; \
                         <{NS}answers> <urn:bench:q:{k}>.\n",
                        i = item(k),
                        q = dt("2026-09-14T21:00:00Z"),
                        a = dt(answered),
                    ));
                }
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

fn median(runs: usize, mut read: impl FnMut()) -> Duration {
    let mut times: Vec<Duration> = (0..runs)
        .map(|_| {
            let start = Instant::now();
            read();
            start.elapsed()
        })
        .collect();
    times.sort();
    times[runs / 2]
}

#[test]
#[ignore = "a measurement: run by hand with --ignored --nocapture"]
fn what_the_grace_costs_over_3000_items() {
    let kernel = uncached_kernel();
    bulk(&kernel, 3_000);
    // Warm the store's own structures once, then time.
    source(&kernel, "urn:iki:ledger:items", &[]);
    source(&kernel, "urn:iki:ledger:next", &[]);
    for (name, args) in [
        ("items", vec![]),
        ("items", vec![("as", "application/json")]),
        ("next", vec![]),
        ("next", vec![("as", "application/json")]),
        ("stalled", vec![]),
        ("doctor", vec![]),
    ] {
        let resource = format!("urn:iki:ledger:{name}");
        let time = median(9, || {
            source(&kernel, &resource, &args);
        });
        println!(
            "{name:<6} {:<24} median of 9: {:>9.2} ms",
            format!("{args:?}"),
            time.as_secs_f64() * 1000.0
        );
    }
}
