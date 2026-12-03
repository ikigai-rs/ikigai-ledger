//! **A listing sorted by one timestamp reads the candidates for its page, and its page is
//! the page sorting the whole match gives** (ledger #4722).
//!
//! `sort=created`, `-created` and `modified` sorted every matching item's whole record before
//! cutting `limit`; they now select the page's candidates in the store. This is a
//! differential test against the old path: `sort=K,-number` still sorts the whole match in
//! the listing, and its tie-break after `-number` is the one `sort=K` uses, so the two must
//! answer the same page and the same total. The ledgers are randomized and hand edited
//! with ties, missing, doubled, malformed, offset and over-precise timestamps, and odd
//! numbers.

mod common;

use common::*;

const LIVE: &str = "urn:iki:ledger:graph:default";
const MODIFIED: &str = "http://purl.org/dc/terms/modified";
const CREATED: &str = "http://purl.org/dc/terms/created";
const NUMBER: &str = "urn:iki:ledger:number";
const DT: &str = "http://www.w3.org/2001/XMLSchema#dateTime";

/// A small deterministic generator, so a failure names its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn hand_edit(kernel: &ikigai_core::Kernel, update: &str) {
    sink(
        kernel,
        "urn:iki:store:graph-update",
        &[("graph", LIVE), ("content", update)],
    );
}

fn clear(kernel: &ikigai_core::Kernel, iri: &str, predicate: &str) {
    hand_edit(
        kernel,
        &format!(
            "DELETE {{ GRAPH <{LIVE}> {{ <{iri}> <{predicate}> ?o }} }} \
             WHERE {{ GRAPH <{LIVE}> {{ <{iri}> <{predicate}> ?o }} }}"
        ),
    );
}

fn add(kernel: &ikigai_core::Kernel, iri: &str, predicate: &str, object: &str) {
    hand_edit(
        kernel,
        &format!("INSERT DATA {{ GRAPH <{LIVE}> {{ <{iri}> <{predicate}> {object} }} }}"),
    );
}

/// A timestamp value: mostly canonical and coarse (so keys tie), sometimes not.
fn timestamp(rng: &mut Rng) -> String {
    let minute = rng.below(6);
    let canonical = |fraction: &str| format!("\"2026-01-01T10:0{minute}:00{fraction}Z\"^^<{DT}>");
    match rng.below(14) {
        0 => "\"yesterday\"".to_string(),
        1 => format!("\"2026-01-01T12:0{minute}:00+02:00\"^^<{DT}>"),
        2 => canonical(".0004"),
        3 => canonical(".5"),
        4 => format!("\"2026-01-01T10:0{minute}:00\""),
        5 => format!("\"1960-01-01T10:0{minute}:00Z\"^^<{DT}>"),
        6 => format!("\"2026-02-30T10:0{minute}:00Z\""),
        _ => canonical(""),
    }
}

/// A ledger of `n` items, about 60% labeled `hot`, with hand-edited timestamps and numbers.
fn ledger(seed: u64, n: usize) -> ikigai_core::Kernel {
    let kernel = kernel();
    let mut rng = Rng(seed);
    for i in 0..n {
        let labels = if rng.below(10) < 6 { "hot" } else { "cold" };
        let iri = append_iri(&kernel, &format!("item {i}"), &[("labels", labels)]);
        for predicate in [CREATED, MODIFIED] {
            match rng.below(8) {
                // Leave the kernel's own timestamp.
                0..=2 => {}
                3 => clear(&kernel, &iri, predicate),
                4 => {
                    clear(&kernel, &iri, predicate);
                    add(&kernel, &iri, predicate, &timestamp(&mut rng));
                    add(&kernel, &iri, predicate, &timestamp(&mut rng));
                }
                _ => {
                    clear(&kernel, &iri, predicate);
                    add(&kernel, &iri, predicate, &timestamp(&mut rng));
                }
            }
        }
        match rng.below(25) {
            0 => {
                clear(&kernel, &iri, NUMBER);
                add(&kernel, &iri, NUMBER, "\"7\"");
            }
            1 => add(&kernel, &iri, NUMBER, "3"),
            2 => {
                clear(&kernel, &iri, NUMBER);
                add(&kernel, &iri, NUMBER, "5");
            }
            _ => {}
        }
    }
    kernel
}

/// The page's IRIs, in order, and the total, from the JSON face.
fn page(kernel: &ikigai_core::Kernel, args: &[(&str, &str)]) -> (Vec<String>, u64) {
    let mut all = vec![("as", "application/json"), ("status", "all")];
    all.extend_from_slice(args);
    let doc: serde_json::Value =
        serde_json::from_str(&source(kernel, "urn:iki:ledger:items", &all)).expect("JSON");
    let iris = doc["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["iri"].as_str().expect("an iri").to_string())
        .collect();
    (iris, doc["total"].as_u64().expect("a total"))
}

#[test]
fn a_timestamp_sorted_page_is_the_whole_sort_page() {
    for seed in [0x9e37_79b9_7f4a_7c15, 0x2545_f491_4f6c_dd1d, 7] {
        let kernel = ledger(seed, 60);
        let mut compared = 0;
        for key in ["created", "-created", "modified", "-modified"] {
            let whole = format!("{key},-number");
            for labels in [None, Some("hot")] {
                for (offset, limit) in [
                    ("0", "1"),
                    ("0", "5"),
                    ("3", "4"),
                    ("17", "10"),
                    ("0", "0"),
                    ("58", "5"),
                ] {
                    let mut args = vec![("offset", offset), ("limit", limit)];
                    if let Some(labels) = labels {
                        args.push(("labels", labels));
                    }
                    let mut new = args.clone();
                    new.push(("sort", key));
                    let mut old = args.clone();
                    old.push(("sort", whole.as_str()));
                    let (new_page, new_total) = page(&kernel, &new);
                    let (old_page, old_total) = page(&kernel, &old);
                    assert_eq!(
                        new_page, old_page,
                        "seed {seed:#x}, sort={key}, labels={labels:?}, offset={offset}, limit={limit}"
                    );
                    assert_eq!(
                        new_total, old_total,
                        "seed {seed:#x}, sort={key}, labels={labels:?}: the total"
                    );
                    compared += 1;
                }
            }
        }
        assert_eq!(compared, 48);
    }
}

/// The plain face's footer reports the same total over the new path.
#[test]
fn the_plain_total_is_unchanged() {
    let kernel = ledger(11, 30);
    for key in ["created", "-created", "modified"] {
        let new = source(
            &kernel,
            "urn:iki:ledger:items",
            &[
                ("status", "all"),
                ("sort", key),
                ("limit", "2"),
                ("offset", "1"),
            ],
        );
        let whole = format!("{key},-number");
        let old = source(
            &kernel,
            "urn:iki:ledger:items",
            &[
                ("status", "all"),
                ("sort", &whole),
                ("limit", "2"),
                ("offset", "1"),
            ],
        );
        assert_eq!(new, old, "sort={key}");
    }
}
