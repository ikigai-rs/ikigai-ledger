//! **A cross-ledger link carries its target's ledger and number** (ledger #4723): in the item
//! document and in a listing row, for a caller who may read the target's ledger; `null` for one
//! who may not; same-ledger links unchanged.

mod common;

use common::*;
use ikigai_core::{Capability, Kernel, Verb};

fn at(ledger: &str, resource: &str) -> String {
    format!("urn:iki:ledger:{ledger}:{resource}")
}

fn file(kernel: &Kernel, ledger: &str, title: &str) -> String {
    sink(kernel, &at(ledger, "append"), &[("content", title)])
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_string()
}

fn reader(ledgers: &[&str]) -> Capability {
    let mut scopes = Vec::new();
    for l in ledgers {
        scopes.push(format!("urn:cap:ledger:read:{l}"));
        scopes.push(graph_read(l));
    }
    Capability::scoped(scopes)
}

/// `cli#1` relates to `acme#2` (another ledger), `cli#2` (same ledger).
fn setup() -> (Kernel, String, String) {
    let kernel = kernel();
    file(&kernel, "cli", "Subject");
    let same = file(&kernel, "cli", "Neighbor");
    file(&kernel, "acme", "First");
    let far = file(&kernel, "acme", "Second");
    for target in [&far, &same] {
        sink(
            &kernel,
            &at("cli", "link"),
            &[("item", "1"), ("content", target), ("type", "related")],
        );
    }
    (kernel, far, same)
}

fn links(doc: &serde_json::Value) -> Vec<serde_json::Value> {
    doc["links"].as_array().unwrap().clone()
}

fn find(doc: &serde_json::Value, iri: &str) -> serde_json::Value {
    links(doc)
        .into_iter()
        .find(|l| l["target"]["iri"] == iri)
        .unwrap()["target"]
        .clone()
}

fn item_doc(kernel: &Kernel, cap: &Capability) -> serde_json::Value {
    let text = try_as(
        kernel,
        cap,
        Verb::Source,
        &at("cli", "item:1"),
        &[("as", "application/json")],
    )
    .unwrap();
    serde_json::from_str::<serde_json::Value>(&text).unwrap()["item"].clone()
}

fn row_doc(kernel: &Kernel, cap: &Capability) -> serde_json::Value {
    let text = try_as(
        kernel,
        cap,
        Verb::Source,
        &at("cli", "items"),
        &[("as", "application/json")],
    )
    .unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    doc["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["number"] == 1)
        .unwrap()
        .clone()
}

#[test]
fn a_readable_target_carries_its_ledger_number_and_display() {
    let (kernel, far, same) = setup();
    let cap = reader(&["cli", "acme"]);
    for doc in [item_doc(&kernel, &cap), row_doc(&kernel, &cap)] {
        let t = find(&doc, &far);
        assert_eq!(t["ledger"], "acme");
        assert_eq!(t["number"], 2);
        assert_eq!(t["display"], "acme#2");
        let s = find(&doc, &same);
        assert_eq!(s["number"], 2);
        assert_eq!(s["display"], "cli#2");
        assert!(s.get("ledger").is_none(), "same-ledger refs are unchanged");
    }
}

#[test]
fn an_unreadable_target_ledger_stays_null() {
    let (kernel, far, same) = setup();
    let cap = reader(&["cli"]);
    for doc in [item_doc(&kernel, &cap), row_doc(&kernel, &cap)] {
        let t = find(&doc, &far);
        assert!(t["number"].is_null() && t["display"].is_null(), "{t}");
        assert!(t.get("ledger").is_none(), "{t}");
        assert_eq!(find(&doc, &same)["display"], "cli#2");
    }
}
