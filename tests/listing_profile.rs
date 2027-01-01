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
//! The separate `unmet_condition_profile` uses a fresh PROFILE_DIR and fixed sizes.
//! See docs/design/unmet-close-listing.md for the fixture and cold/warm protocol.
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
#[path = "common/scale.rs"]
mod scale;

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
    match std::env::var("PROFILE_DIR") {
        Ok(dir) => kernel_over(DurableStore::open(std::path::Path::new(&dir)).expect("open")),
        Err(_) => kernel_over(DurableStore::in_memory().expect("an in-memory store")),
    }
}

fn kernel_over(store: DurableStore) -> Kernel {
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

// ------------------------------------------------------------------ the parts of the fused query
//
// Ledger #4732. The cold `limit=1 status=all` listing is ONE store query: the count, the
// candidate selection and the records, fused. These are hand-written copies of that query as
// the store sees it (the text the listing sends, captured and cut into its parts), each with
// one part kept. Run by hand, on a persistent store, in release:
//
// ```text
// PROFILE_DIR=/tmp/parts cargo test --release --test listing_profile parts -- --ignored --nocapture
// ```
//
// `PROFILE_ITEMS` [5000] and `PROFILE_OTHER` [`0,1000000,3000000`] set the shapes as above.
// COLD is a store freshly reopened from its directory (the previous handle dropped, so the
// store's own block cache is empty) and the first query of that handle, median of 5 reopens.
// The operating system's file cache is NOT dropped (that needs privileges), so cold here is
// the store's cold, not the disk's. WARM is the same query repeated on one handle, median of
// 5 after one unmeasured run.

const G: &str = "urn:iki:ledger:graph:default";
const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const DCT: &str = "http://purl.org/dc/terms/";
const DT: &str = "http://www.w3.org/2001/XMLSchema#dateTime";
const XSD_INT: &str = "http://www.w3.org/2001/XMLSchema#integer";

/// The patterns every listed item matches (`status=all` adds no clause).
fn listed() -> String {
    format!(
        "?item <{RDF_TYPE}> <{NS}Item> ;\n  <{NS}number> ?number ;\n  <{DCT}title> ?title ;\n  \
         <{NS}status> ?status .\n"
    )
}

fn canonical_ts(var: &str) -> String {
    format!(
        "(isLiteral({var}) && REGEX(STR({var}), \"^(19[7-9][0-9]|[2-9][0-9][0-9][0-9])-[0-9][0-9]-[0-9][0-9]T([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](\\\\.[0-9]{{1,3}})?Z$\") \
         && COALESCE(isLiteral(<{DT}>(STR({var}))), false))"
    )
}

fn canonical_num(var: &str) -> String {
    format!(
        "(isLiteral({var}) && DATATYPE({var}) = <{XSD_INT}> && REGEX(STR({var}), \"^(0|[1-9][0-9]{{0,17}})$\"))"
    )
}

/// The count subquery.
fn count_part() -> String {
    format!(
        "{{ SELECT (COUNT(DISTINCT ?item) AS ?listed) WHERE {{ GRAPH <{G}> {{ {} }} }} }}",
        listed()
    )
}

/// The ordered candidate ids, `LIMIT limit`, for `sort` (`None` the default: latest
/// modified; `Some("created")`: earliest created).
fn selection_part(sort: Option<&str>, limit: usize) -> String {
    let (expression, direction) = match sort {
        None => (
            format!("COALESCE(MAX(<{DT}>(?modified)), MIN(<{DT}>(?created)))"),
            "DESC",
        ),
        Some(_) => (
            format!("COALESCE(MIN(<{DT}>(?created)), MAX(<{DT}>(?modified)))"),
            "ASC",
        ),
    };
    let doubtful = format!(
        "{{ ?item <{DCT}created>|<{DCT}modified> ?doubt . FILTER(!{}) }} UNION \
         {{ ?item <{NS}number> ?doubt . FILTER(!{} || ?doubt != ?number) }}",
        canonical_ts("?doubt"),
        canonical_num("?doubt"),
    );
    let ranked = format!(
        "GRAPH <{G}> {{ {}FILTER({})\nFILTER NOT EXISTS {{ {doubtful} }}\n\
         OPTIONAL {{ ?item <{DCT}created> ?created }}\nOPTIONAL {{ ?item <{DCT}modified> ?modified }}\n }}",
        listed(),
        canonical_num("?number"),
    );
    let unranked = format!("GRAPH <{G}> {{ {}{{ {doubtful} }}\n }}", listed());
    format!(
        "{{ SELECT DISTINCT ?item WHERE {{ \
         {{ SELECT ?item WHERE {{ \
         {{ SELECT ?item ({expression} AS ?sortKey) (MAX(?number) AS ?n) WHERE {{ {ranked} }} \
         GROUP BY ?item }} FILTER(BOUND(?sortKey)) }} \
         ORDER BY {direction}(?sortKey) DESC(?n) ?item LIMIT {limit} }} \
         UNION {{ SELECT DISTINCT ?item WHERE {{ {unranked} }} }} }} }}"
    )
}

const COLUMNS: &str = "?item ?kind ?number ?title ?body ?status ?reason ?priority ?deferred \
     ?author ?revision ?raised ?key ?holder ?purpose ?created ?modified ?state ?claimKind ?lease \
     ?expires ?principal ?epoch ?awaiting ?authorSource ?committer ?committedAt ?createdSource \
     ?modifiedSource ?claimedModified";

/// The records patterns, after whatever bound `?item`.
fn records_patterns() -> String {
    let optional = |p: &str, v: &str| format!("OPTIONAL {{ ?item <{p}> ?{v} }}\n");
    let mut out = format!(
        "{}OPTIONAL {{ ?item <{DCT}created> ?created }}\nOPTIONAL {{ ?item <{DCT}modified> ?modified }}\n\
         OPTIONAL {{ ?item <{RDF_TYPE}> ?kind . FILTER(?kind != <{NS}Item>) }}\n",
        listed()
    );
    for (p, v) in [
        ("body", "body"),
        ("closedReason", "reason"),
        ("priority", "priority"),
        ("deferred", "deferred"),
        ("author", "author"),
        ("revision", "revision"),
        ("raised", "raised"),
        ("key", "key"),
        ("claimedBy", "holder"),
        ("purpose", "purpose"),
        ("state", "state"),
        ("claimKind", "claimKind"),
        ("lease", "lease"),
        ("leaseExpires", "expires"),
        ("claimPrincipal", "principal"),
        ("claimEpoch", "epoch"),
        ("awaiting", "awaiting"),
        ("authorSource", "authorSource"),
        ("committer", "committer"),
        ("committedAt", "committedAt"),
        ("createdSource", "createdSource"),
        ("modifiedSource", "modifiedSource"),
        ("claimedModified", "claimedModified"),
    ] {
        out.push_str(&optional(&format!("{NS}{p}"), v));
    }
    out
}

/// Count, then candidates and records in the OPTIONAL: the listing's own query.
fn fused_query(sort: Option<&str>) -> String {
    format!(
        "SELECT {COLUMNS} ?listed WHERE {{ {}OPTIONAL {{ GRAPH <{G}> {{ {}{} }} }} }}",
        count_part(),
        selection_part(sort, 1),
        records_patterns()
    )
}

fn count_query() -> String {
    format!("SELECT ?listed WHERE {{ {} }}", count_part())
}

fn selection_query(sort: Option<&str>) -> String {
    format!(
        "SELECT ?item WHERE {{ GRAPH <{G}> {{ {} }} }}",
        selection_part(sort, 1)
    )
}

fn records_query(id: &str) -> String {
    format!(
        "SELECT {COLUMNS} WHERE {{ GRAPH <{G}> {{ BIND(<{id}> AS ?item)\n{} }} }}",
        records_patterns()
    )
}

fn reopen(dir: &str) -> Kernel {
    kernel_over(DurableStore::open(std::path::Path::new(dir)).expect("reopen the store"))
}

/// The ids in a `urn:iki:store:select` answer's `?item` column (the SPARQL JSON of the door).
fn first_item(answer: &str) -> String {
    let at = answer.find("urn:iki:ledger:").expect("a selected item");
    answer[at..]
        .split(|c: char| c == '"' || c == '>' || c.is_whitespace())
        .next()
        .unwrap()
        .to_string()
}

/// (cold, warm) medians in ms of one query on the persistent store at `dir`.
fn cold_warm(dir: &str, query: &str) -> (f64, f64) {
    let mut cold = Vec::new();
    for _ in 0..5 {
        let kernel = reopen(dir);
        let start = Instant::now();
        select(&kernel, query);
        cold.push(start.elapsed());
        drop(kernel);
    }
    cold.sort();
    let kernel = reopen(dir);
    select(&kernel, query);
    let warm = median(5, || {
        select(&kernel, query);
    });
    (ms(cold[2]), ms(warm))
}

#[test]
#[ignore = "a measurement: run by hand with --ignored --nocapture"]
fn parts_of_the_fused_query_by_store_size() {
    let dir = std::env::var("PROFILE_DIR").expect("PROFILE_DIR names the persistent store");
    let items = param("PROFILE_ITEMS", 5000);
    let sizes: Vec<usize> = std::env::var("PROFILE_OTHER")
        .unwrap_or_else(|_| "0,1000000,3000000".into())
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let mut other = 0;
    // `PROFILE_REUSE=1` measures a store an earlier run filled (same items, other quads at
    // the largest size), without filling again.
    let reuse = std::env::var("PROFILE_REUSE").is_ok();
    if reuse {
        other = sizes.iter().copied().max().unwrap_or(0);
    } else {
        let kernel = reopen(&dir);
        fill(&kernel, items);
    }
    println!("\n{items} items in the listed ledger; cold / warm median of 5, ms");
    println!("{:>9} {:<28} {:>9} {:>9}", "other", "part", "cold", "warm");
    for want in sizes {
        {
            let kernel = reopen(&dir);
            add_other(&kernel, &mut other, want);
        }
        let sorts = [("default", None), ("created", Some("created"))];
        // The records query takes the id the selection chose.
        let kernel = reopen(&dir);
        let ids: Vec<String> = sorts
            .iter()
            .map(|(_, sort)| first_item(&select(&kernel, &selection_query(*sort))))
            .collect();
        drop(kernel);
        let mut rows: Vec<(String, String)> = vec![
            (
                "floor (SELECT ?s LIMIT 1)".into(),
                "SELECT ?s WHERE { ?s ?p ?o } LIMIT 1".into(),
            ),
            ("count only".into(), count_query()),
        ];
        for ((name, sort), id) in sorts.iter().zip(&ids) {
            rows.push((format!("selection only, {name}"), selection_query(*sort)));
            rows.push((format!("records only, {name}"), records_query(id)));
            rows.push((format!("fused, {name}"), fused_query(*sort)));
        }
        for (name, query) in rows {
            let (cold, warm) = cold_warm(&dir, &query);
            println!("{want:>9} {name:<28} {cold:>9.1} {warm:>9.1}");
        }
    }
}

// ------------------------------------------------------------------ a stored sort key
//
// Ledger #4734. What a precomputed sort key saves on the selection, and whether it stops the
// selection growing with the ledger. The fill step (and only it: the ledger does not write
// these) gives each item two literals in the ledger's graph, `ledger:sortKey` for the default
// sort and `ledger:sortKeyCreated` for `sort=created`: a fixed-width string whose ascending
// order is that sort's order. They are written from the current selection's own order, so
// `ORDER BY ?key` picks exactly what the current selection picks (checked below). Run by hand:
//
// ```text
// PROFILE_DIR=/tmp/keyed cargo test --release --test listing_profile keyed -- --ignored --nocapture
// ```
//
// `PROFILE_ITEMS` [5000] and `PROFILE_OTHER` [`0,3000000`]; `PROFILE_REUSE=1` as above.
// COLD and WARM as above.
//
// The store has no way to read a predicate's values in order without visiting every subject:
// its `ORDER BY` collects every row and sorts them (spareval 0.2.9, `src/eval.rs`,
// `GraphPattern::OrderBy`: `.collect::<Vec<_>>()` then `sort_unstable_by`, with no top-k for a
// following `LIMIT`), and `Store::quads_for_pattern` (oxigraph 0.5.13, `src/store.rs`) takes
// exact terms only, no range. So the keyed queries still read every candidate item.

const SORT_KEY: &str = "https://ikigai-rs.dev/ns/ledger#sortKey";
const SORT_KEY_CREATED: &str = "https://ikigai-rs.dev/ns/ledger#sortKeyCreated";

fn key_predicate(sort: Option<&str>) -> &'static str {
    match sort {
        None => SORT_KEY,
        Some(_) => SORT_KEY_CREATED,
    }
}

/// Every `urn:iki:ledger:` id in a select answer, in answer order.
fn all_items(answer: &str) -> Vec<String> {
    answer
        .match_indices("urn:iki:ledger:")
        .map(|(at, _)| {
            answer[at..]
                .split(|c: char| c == '"' || c == '>' || c.is_whitespace())
                .next()
                .unwrap()
                .to_string()
        })
        .filter(|id| !id.starts_with(G))
        .collect()
}

/// The current selection's full order for `sort`, as ids.
fn current_order(kernel: &Kernel, sort: Option<&str>, items: usize) -> Vec<String> {
    let (expression, direction) = match sort {
        None => (
            format!("COALESCE(MAX(<{DT}>(?modified)), MIN(<{DT}>(?created)))"),
            "DESC",
        ),
        Some(_) => (
            format!("COALESCE(MIN(<{DT}>(?created)), MAX(<{DT}>(?modified)))"),
            "ASC",
        ),
    };
    let query = format!(
        "SELECT ?item WHERE {{ {{ SELECT ?item ({expression} AS ?sortKey) (MAX(?number) AS ?n) \
         WHERE {{ GRAPH <{G}> {{ {}OPTIONAL {{ ?item <{DCT}created> ?created }}\n\
         OPTIONAL {{ ?item <{DCT}modified> ?modified }} }} }} GROUP BY ?item }} }} \
         ORDER BY {direction}(?sortKey) DESC(?n) ?item",
        listed()
    );
    let order = all_items(&select(kernel, &query));
    assert_eq!(order.len(), items, "every item ranked once");
    order
}

/// Write each item's key for `sort`: its rank in the current order, zero-padded.
fn write_keys(kernel: &Kernel, sort: Option<&str>, items: usize) {
    let order = current_order(kernel, sort, items);
    let p = key_predicate(sort);
    let ranked: Vec<(usize, &String)> = order.iter().enumerate().collect();
    for chunk in ranked.chunks(2_000) {
        let body: String = chunk
            .iter()
            .map(|(rank, id)| format!("<{id}> <{p}> \"{rank:020}\" .\n"))
            .collect();
        sink(
            kernel,
            "urn:iki:store:update",
            &[(
                "content",
                &format!("INSERT DATA {{ GRAPH <{G}> {{ {body} }} }}"),
            )],
        );
    }
}

/// The keyed selection: the same graph and listed patterns, the key instead of the
/// computed order, `status` open when `open` (the default filter), from `offset`.
fn keyed_query(sort: Option<&str>, open: bool, offset: usize) -> String {
    let status = if open {
        format!("?item <{NS}status> <{NS}open> .\n")
    } else {
        String::new()
    };
    format!(
        "SELECT ?item WHERE {{ GRAPH <{G}> {{ {}{status}?item <{}> ?key . }} }} \
         ORDER BY ?key LIMIT 1 OFFSET {offset}",
        listed(),
        key_predicate(sort)
    )
}

/// The current selection (PR 166's selection-only query), `status` open when `open`, from
/// `offset`: the same rows as `keyed_query`.
fn current_query(sort: Option<&str>, open: bool, offset: usize) -> String {
    let mut inner = selection_part(sort, 1);
    if open {
        let filtered = format!("{}?item <{NS}status> <{NS}open> .\n", listed());
        inner = inner.replace(&listed(), &filtered);
    }
    if offset > 0 {
        inner = inner.replacen(" LIMIT 1 ", &format!(" LIMIT 1 OFFSET {offset} "), 1);
    }
    format!("SELECT ?item WHERE {{ GRAPH <{G}> {{ {inner} }} }}")
}

#[test]
#[ignore = "a measurement: run by hand with --ignored --nocapture"]
fn keyed_selection_by_store_size() {
    let dir = std::env::var("PROFILE_DIR").expect("PROFILE_DIR names the persistent store");
    let items = param("PROFILE_ITEMS", 5000);
    let sizes: Vec<usize> = std::env::var("PROFILE_OTHER")
        .unwrap_or_else(|_| "0,3000000".into())
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let mut other = 0;
    if std::env::var("PROFILE_REUSE").is_ok() {
        other = sizes.iter().copied().max().unwrap_or(0);
    } else {
        let kernel = reopen(&dir);
        let started = Instant::now();
        fill(&kernel, items);
        for sort in [None, Some("created")] {
            write_keys(&kernel, sort, items);
        }
        println!(
            "\nfilled {items} items and their keys in {:.1}s",
            started.elapsed().as_secs_f64()
        );
    }
    println!("\n{items} items in the listed ledger; cold / warm median of 5, ms");
    println!(
        "{:>9} {:<36} {:>9} {:>9}",
        "other", "selection", "cold", "warm"
    );
    for want in sizes {
        {
            let kernel = reopen(&dir);
            add_other(&kernel, &mut other, want);
        }
        let mut rows: Vec<(String, String)> = Vec::new();
        for (name, sort) in [("default", None), ("created", Some("created"))] {
            for (status, open) in [("all", false), ("open", true)] {
                for offset in [0, 50, 2500] {
                    let current = current_query(sort, open, offset);
                    let keyed = keyed_query(sort, open, offset);
                    // The key picks what the current selection picks.
                    let kernel = reopen(&dir);
                    let want_id = first_item(&select(&kernel, &current));
                    let got_id = first_item(&select(&kernel, &keyed));
                    assert_eq!(got_id, want_id, "{name} status={status} offset={offset}");
                    drop(kernel);
                    let tag = format!("{name} status={status} offset={offset}");
                    rows.push((format!("current {tag}"), current));
                    rows.push((format!("keyed   {tag}"), keyed));
                }
            }
        }
        for (name, query) in rows {
            let (cold, warm) = cold_warm(&dir, &query);
            println!("{want:>9} {name:<36} {cold:>9.1} {warm:>9.1}");
        }
    }
}

// Ledger #4846. Follow the parts profile's cold/warm protocol, timing the whole
// endpoint, including the JSON page's corpus probe. Check answers outside the timer.
fn profile_condition_read(dir: &str, page: bool, unmet: bool, expected: usize) -> (f64, f64) {
    let mut args = vec![("status", "all"), ("as", "application/json")];
    if unmet {
        args.push(("condition", "unmet"));
    }
    let iri = if page {
        args.extend([("limit", "1"), ("omit", "body,comments,attribution")]);
        "urn:iki:ledger:items"
    } else {
        "urn:iki:ledger:count"
    };
    let read = |kernel: &Kernel| {
        let start = Instant::now();
        let answer = source(kernel, iri, &args);
        let elapsed = start.elapsed();
        let doc: serde_json::Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(doc["total"], expected, "{iri} {args:?}");
        if page {
            assert_eq!(doc["count"], expected.min(1));
        }
        elapsed
    };
    let mut cold: Vec<_> = (0..5).map(|_| read(&reopen(dir))).collect();
    let kernel = reopen(dir);
    read(&kernel);
    let mut warm: Vec<_> = (0..5).map(|_| read(&kernel)).collect();
    cold.sort();
    warm.sort();
    (ms(cold[2]), ms(warm[2]))
}

#[test]
#[ignore = "a durable listing measurement, run with a fresh PROFILE_DIR"]
fn unmet_condition_profile() {
    let root = std::env::var("PROFILE_DIR").expect("set PROFILE_DIR");
    let declaration = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
        [] a ledger:Condition ; ledger:requires [
            rdfs:label "each child is done" ; ledger:partyLink ledger:parent
        ], [ rdfs:label "owner approves" ; ledger:partyPrincipal <urn:p:owner> ] ."#;
    const SEED: usize = 200;
    let seed = kernel_over(DurableStore::in_memory().unwrap());
    fill(&seed, SEED);
    let quads = scale::dump(&seed);
    for items in [1000, 10000, 20000] {
        let dir = format!("{root}/{items}");
        std::fs::create_dir(&dir).expect("use a fresh PROFILE_DIR");
        scale::load(&reopen(&dir), &quads, SEED, items / SEED);
        let mut previous = 0;
        for conditioned in [0, 10, 100] {
            {
                let kernel = reopen(&dir);
                for n in previous + 1..=conditioned {
                    sink(
                        &kernel,
                        &format!("urn:iki:ledger:item:{n}:condition"),
                        &[("content", declaration)],
                    );
                }
            }
            previous = conditioned;
            for page in [true, false] {
                for unmet in [false, true] {
                    let expected = if unmet { conditioned } else { items };
                    let (cold, warm) = profile_condition_read(&dir, page, unmet, expected);
                    println!("items={items} conditioned={conditioned} page={page} unmet={unmet} cold_ms={cold:.3} warm_ms={warm:.3}");
                }
            }
        }
    }
}
