//! What `claim_digest` in listing rows costs the JSON list (ledger #5487). A measurement, not
//! a check: the test is `#[ignore]`d. Run it by hand, in release, on main and on the change,
//! taking turns between the two builds:
//!
//! ```text
//! cargo test --release --test claim_digest_cost -- --ignored --nocapture
//! ```
//!
//! `COST_ITEMS` [5000] items, every third one claimed, every fifth closed. `COST_READS` [21]
//! uncached reads of `items status=all limit=0 as=application/json`; it prints each one's time
//! and the median, so runs from several processes can be pooled.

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

#[test]
#[ignore = "a measurement: run by hand with --ignored --nocapture"]
fn the_json_list_of_5000_items() {
    let env = |name: &str, default: usize| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let items = env("COST_ITEMS", 5000);
    let reads = env("COST_READS", 21);
    let kernel = uncached_kernel();
    for n in 1..=items {
        sink(
            &kernel,
            "urn:iki:ledger:append",
            &[("content", &format!("Item {n}\n\nA body of a line or two."))],
        );
        if n % 3 == 0 {
            sink(
                &kernel,
                "urn:iki:ledger:claim",
                &[("item", &n.to_string()), ("content", "worker-1")],
            );
        } else if n % 5 == 0 {
            sink(&kernel, "urn:iki:ledger:close", &[("item", &n.to_string())]);
        }
    }
    let args = [
        ("status", "all"),
        ("limit", "0"),
        ("as", "application/json"),
    ];
    // One unmeasured read, so the first measured one is not the first ever.
    let page = source(&kernel, "urn:iki:ledger:items", &args);
    println!("COST rows_bytes={}", page.len());
    let mut times: Vec<Duration> = (0..reads)
        .map(|_| {
            let start = Instant::now();
            source(&kernel, "urn:iki:ledger:items", &args);
            let took = start.elapsed();
            println!("COST read_ms={:.3}", took.as_secs_f64() * 1000.0);
            took
        })
        .collect();
    times.sort();
    println!(
        "COST items={items} reads={reads} median_ms={:.3}",
        times[reads / 2].as_secs_f64() * 1000.0
    );
}
