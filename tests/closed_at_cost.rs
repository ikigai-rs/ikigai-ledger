//! What `closed_at` costs the JSON list (ledger #5285). A measurement, not a check: the test is
//! `#[ignore]`d. Run it by hand, in release, before and after a change to the list's query:
//!
//! ```text
//! cargo test --release --test closed_at_cost -- --ignored --nocapture
//! ```
//!
//! `COST_ITEMS` [5000] items, every other one closed. Each row is the median of 9 reads of
//! `items status=all as=application/json` at `limit=50` (the default page) and `limit=0` (500),
//! uncached.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use ikigai_core::{CachePolicy, EntryFacts, Fallback, Kernel, Space};
use ikigai_store::DurableStore;

use common::*;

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
    let store = DurableStore::in_memory().expect("an in-memory store");
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
        .with_cache_policy(Arc::new(NoCache))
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
fn the_json_list_at_size() {
    let items: usize = std::env::var("COST_ITEMS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5000);
    let kernel = uncached_kernel();
    for n in 1..=items {
        sink(
            &kernel,
            "urn:iki:ledger:append",
            &[("content", &format!("Item {n}\n\nA body of a line or two."))],
        );
        if n % 2 == 0 {
            sink(&kernel, "urn:iki:ledger:close", &[("item", &n.to_string())]);
        }
    }
    for limit in ["50", "0"] {
        let args = [
            ("status", "all"),
            ("limit", limit),
            ("as", "application/json"),
        ];
        // One unmeasured read, so the first measured one is not the first ever.
        source(&kernel, "urn:iki:ledger:items", &args);
        let took = median(9, || {
            source(&kernel, "urn:iki:ledger:items", &args);
        });
        println!(
            "COST items={items} limit={limit} median_ms={:.1}",
            took.as_secs_f64() * 1000.0
        );
    }
}
