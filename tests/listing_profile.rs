//! Where a cold `limit=1` listing spends its time on a store of real size (ledger #4730).
//! A measurement, not a check: every test here is `#[ignore]`d. Run it by hand, in release:
//!
//! ```text
//! cargo test --release --test listing_profile -- --ignored --nocapture
//! ```
//!
//! Every shape is a parameter, by environment variable (defaults in brackets):
//! `PROFILE_ITEMS` [5000] items in the listed ledger; `PROFILE_COMMENTS` [2], `PROFILE_LABELS`
//! [2], `PROFILE_LINKS` [1] (links per item, to the previous item), `PROFILE_EVENTS` [2]
//! (history events per item, as `edit`s); `PROFILE_OTHER` [`0,100000,1000000,3000000`], the
//! quads in OTHER graphs of the same store, swept in order on ONE growing store.
//!
//! `PROFILE_DIR` [unset] names a directory for the persistent store (default: in memory).
//!
//! Each size reports, for the default sort and `sort=created`, at `limit=1`, uncached:
//! the whole read (median of 5), and the median of every store call it makes, split into the
//! time inside the kernel's store door (the store's evaluation plus the door) and the time
//! parsing the answer, when `StoreClient::select` carries a timer that prints
//! `PROFILE select store_us=.. parse_us=.. head=..` to stderr while `LEDGER_PROFILE` is set (a
//! temporary local patch around `self.query(..)` and `parse_results`; the shipped build has
//! none). Without it only the whole read and the one-shot floor are reported.
//! `floor` is a trivial `SELECT` through the same door: the cost of the door with no work.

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
    // `PROFILE_DIR=/some/dir` measures the persistent (on-disk) store, as a server runs it.
    let store = match std::env::var("PROFILE_DIR") {
        Ok(dir) => DurableStore::open(std::path::Path::new(&dir)).expect("open the store"),
        Err(_) => DurableStore::in_memory().expect("an in-memory store"),
    };
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
        .with_cache_policy(Arc::new(NoCache))
}

fn param(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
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

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Fill the listed ledger: `items` items, each with comments, labels, links and history.
fn fill(kernel: &Kernel, items: usize) {
    let comments = param("PROFILE_COMMENTS", 2);
    let labels = param("PROFILE_LABELS", 2);
    let links = param("PROFILE_LINKS", 1);
    let events = param("PROFILE_EVENTS", 2);
    for n in 1..=items {
        let label_list = (0..labels)
            .map(|l| format!("label{}", (n + l) % 40))
            .collect::<Vec<_>>()
            .join(",");
        let mut args = vec![("content", format!("Item {n}\n\nA body of a line or two."))];
        if labels > 0 {
            args.push(("labels", label_list));
        }
        let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
        sink(kernel, "urn:iki:ledger:append", &args);
        for c in 0..comments {
            sink(
                kernel,
                "urn:iki:ledger:comment",
                &[
                    ("item", &n.to_string()),
                    ("content", &format!("comment {c} on {n}")),
                    ("author", "chris"),
                ],
            );
        }
        if n > 1 {
            for l in 0..links.min(n - 1) {
                sink(
                    kernel,
                    "urn:iki:ledger:link",
                    &[
                        ("item", &n.to_string()),
                        ("content", &(n - 1 - l).to_string()),
                        ("type", "related"),
                    ],
                );
            }
        }
        for e in 0..events {
            sink(
                kernel,
                "urn:iki:ledger:label",
                &[("item", &n.to_string()), ("content", &format!("ev{e}"))],
            );
        }
    }
}

/// Add quads to graphs OTHER than the ledger's, in 100 graphs, `chunk` quads per update.
fn add_other(kernel: &Kernel, have: &mut usize, want: usize) {
    let chunk = 8_000; // the store refuses an update over 1 MiB
    while *have < want {
        let upto = (*have + chunk).min(want);
        let mut body = String::new();
        for i in *have..upto {
            body.push_str(&format!(
                "GRAPH <urn:bench:other:{}> {{ <urn:bench:s:{}> <urn:bench:p:{}> \"value {i}\" . }}\n",
                i % 100,
                i / 5,
                i % 7
            ));
        }
        sink(
            kernel,
            "urn:iki:store:update",
            &[("content", &format!("INSERT DATA {{ {body} }}"))],
        );
        *have = upto;
    }
}

#[test]
#[ignore = "a measurement: run by hand with --ignored --nocapture"]
fn cold_listing_by_store_size() {
    let items = param("PROFILE_ITEMS", 5000);
    let sizes: Vec<usize> = std::env::var("PROFILE_OTHER")
        .unwrap_or_else(|_| "0,100000,1000000,3000000".into())
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let kernel = uncached_kernel();
    let started = Instant::now();
    fill(&kernel, items);
    println!(
        "\nfilled {items} items in {:.1}s",
        started.elapsed().as_secs_f64()
    );
    let mut other = 0;
    println!("(median of 5 cold reads, ms; limit=1 status=all omit=body,comments,attribution)");
    println!(
        "{:>9} {:>8} {:>10} {:>10}",
        "other", "floor", "default", "created"
    );
    for want in sizes {
        add_other(&kernel, &mut other, want);
        let floor = median(5, || {
            select(&kernel, "SELECT ?s WHERE { ?s ?p ?o } LIMIT 1");
        });
        let mut cells = Vec::new();
        for sort in [None, Some("created")] {
            let mut args = vec![
                ("status", "all"),
                ("limit", "1"),
                ("omit", "body,comments,attribution"),
                ("as", "application/json"),
            ];
            if let Some(sort) = sort {
                args.push(("sort", sort));
            }
            eprintln!("=== other={want} sort={}", sort.unwrap_or("default"));
            std::env::set_var("LEDGER_PROFILE", "1");
            cells.push(median(5, || {
                source(&kernel, "urn:iki:ledger:items", &args);
            }));
            std::env::remove_var("LEDGER_PROFILE");
        }
        println!(
            "{want:>9} {:>8.1} {:>10.1} {:>10.1}",
            ms(floor),
            ms(cells[0]),
            ms(cells[1])
        );
    }
}
