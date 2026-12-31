//! **An item's faces say when it closed** (ledger #5285). The store kept `ledger:closedAt`
//! (and `ledger:closedAtSource` for an imported date), but no JSON or text face of an item
//! carried it, so a client showing closed items guessed from `modified`, which every later
//! comment moves. Each test here failed on 0.28.1 (`32931f1`) because of that.
//!
//! What the store holds, which these tests read straight from the graph beside each face:
//!
//! - **closed**: exactly one `closedAt`, the close's time.
//! - **closed, reopened**: none: the reopen retracts `closedAt` and `closedAtSource`.
//! - **closed, reopened, closed again**: exactly one `closedAt`, the second close's time: the
//!   close replaces the value while the item is open, and the reopen left none.
//!
//! The imported date (`closed_at_source`) is tested beside the import principal it needs, in
//! `tests/attribution_events.rs`.

mod common;

use common::*;
use ikigai_core::Kernel;

const LIVE: &str = "urn:iki:ledger:graph:default";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

/// Every `closedAt` the store holds for item `number`, as stored.
fn stored_closed_at(kernel: &Kernel, number: i64) -> Vec<String> {
    let answer = select(
        kernel,
        &format!(
            "SELECT ?at WHERE {{ GRAPH <{LIVE}> {{ ?i <{NS}number> {number} ; \
             <{NS}closedAt> ?at }} }}"
        ),
    );
    answer
        .lines()
        .filter(|line| line.contains("20"))
        .map(|line| line.to_string())
        .collect()
}

fn item_json(kernel: &Kernel, number: i64) -> serde_json::Value {
    let view = source(
        kernel,
        &format!("urn:iki:ledger:item:{number}"),
        &[("as", "application/json")],
    );
    serde_json::from_str::<serde_json::Value>(&view).expect("JSON")["item"].clone()
}

fn list_json(kernel: &Kernel) -> Vec<serde_json::Value> {
    let view = source(
        kernel,
        "urn:iki:ledger:items",
        &[("status", "all"), ("as", "application/json")],
    );
    serde_json::from_str::<serde_json::Value>(&view).expect("JSON")["items"]
        .as_array()
        .expect("items")
        .clone()
}

fn row(rows: &[serde_json::Value], number: i64) -> serde_json::Value {
    rows.iter()
        .find(|r| r["number"] == number)
        .unwrap_or_else(|| panic!("#{number} listed: {rows:?}"))
        .clone()
}

/// `closed_at` as served, which must be there (`null` when there is no date), not missing.
fn closed_at(value: &serde_json::Value) -> serde_json::Value {
    value
        .get("closed_at")
        .unwrap_or_else(|| panic!("no closed_at key: {value}"))
        .clone()
}

fn close(kernel: &Kernel, number: i64) {
    sink(
        kernel,
        "urn:iki:ledger:close",
        &[("item", &number.to_string())],
    );
}

fn reopen(kernel: &Kernel, number: i64) {
    sink(
        kernel,
        "urn:iki:ledger:reopen",
        &[("item", &number.to_string())],
    );
}

fn comment(kernel: &Kernel, number: i64) {
    sink(
        kernel,
        "urn:iki:ledger:comment",
        &[("item", &number.to_string()), ("content", "later")],
    );
}

/// The `closed:` line of the plain face, when there is one.
fn closed_line(kernel: &Kernel, number: i64) -> Option<String> {
    source(kernel, &format!("urn:iki:ledger:item:{number}"), &[])
        .lines()
        .find(|line| line.trim_start().starts_with("closed:"))
        .map(str::to_string)
}

/// ★ A closed item's JSON carries the stored `closedAt` in `created`'s format, and a later
/// comment, which moves `modified`, does not move it.
#[test]
fn a_closed_item_says_when_it_closed() {
    let kernel = kernel();
    append(&kernel, "Fix the thing", &[]);
    close(&kernel, 1);
    let closed = item_json(&kernel, 1);
    comment(&kernel, 1);
    let item = item_json(&kernel, 1);
    let at = item["closed_at"].as_str().expect("closed_at is a string");
    // The format `created` uses: `2026-09-15T00:00:01.000Z`.
    assert_eq!(at.len(), item["created"].as_str().unwrap().len(), "{item}");
    assert!(at.ends_with(".000Z"), "{at}");
    assert_eq!(item["closed_at"], closed["closed_at"], "a comment moved it");
    assert_eq!(
        closed["modified"], closed["closed_at"],
        "closed at the close"
    );
    assert_ne!(item["modified"], item["closed_at"], "modified moved");
    let stored = stored_closed_at(&kernel, 1);
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert!(
        stored[0].contains(at.trim_end_matches(".000Z")),
        "{stored:?} {at}"
    );
    // Not imported, so the key is absent, not null.
    assert!(item.get("closed_at_source").is_none(), "{item}");
}

/// An open item's `closed_at` is `null`, present rather than missing.
#[test]
fn an_open_item_has_a_null_closed_at() {
    let kernel = kernel();
    append(&kernel, "Fix the thing", &[]);
    let item = item_json(&kernel, 1);
    assert!(closed_at(&item).is_null(), "{item}");
    assert!(item.get("closed_at_source").is_none(), "{item}");
    assert_eq!(closed_line(&kernel, 1), None);
}

/// ★ A closed item with no stored `closedAt` (closed before the ledger stored one, never
/// backfilled) says `null`, never `modified` or any other date in its place.
#[test]
fn a_closed_item_without_a_stored_date_says_null() {
    let kernel = kernel();
    append(&kernel, "Fix the thing", &[]);
    close(&kernel, 1);
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!("DELETE WHERE {{ GRAPH <{LIVE}> {{ ?i <{NS}closedAt> ?at }} }}"),
        )],
    );
    assert!(stored_closed_at(&kernel, 1).is_empty());
    let item = item_json(&kernel, 1);
    assert_eq!(item["status"], "closed");
    assert!(closed_at(&item).is_null(), "{item}");
    assert!(closed_at(&row(&list_json(&kernel), 1)).is_null());
    assert_eq!(closed_line(&kernel, 1), None);
}

/// ★ Closed, reopened, closed again: the store holds one `closedAt`, the second close's, and
/// every face shows that one.
#[test]
fn a_reclosed_item_shows_the_latest_close() {
    let kernel = kernel();
    append(&kernel, "Fix the thing", &[]);
    close(&kernel, 1);
    let first = item_json(&kernel, 1)["closed_at"].clone();
    reopen(&kernel, 1);
    close(&kernel, 1);
    let item = item_json(&kernel, 1);
    let second = item["closed_at"]
        .as_str()
        .expect("closed again")
        .to_string();
    assert_ne!(first.as_str(), Some(second.as_str()));
    assert!(
        first.as_str().unwrap() < second.as_str(),
        "{first} {second}"
    );
    let stored = stored_closed_at(&kernel, 1);
    assert_eq!(stored.len(), 1, "one closedAt, the latest: {stored:?}");
    assert!(
        stored[0].contains(second.trim_end_matches(".000Z")),
        "{stored:?}"
    );
    assert_eq!(row(&list_json(&kernel), 1)["closed_at"], second.as_str());
    assert_eq!(
        closed_line(&kernel, 1).as_deref(),
        Some(format!("  closed:   {second}").as_str())
    );
}

/// ★ A reopened item shows no close: the store holds no `closedAt` for it.
#[test]
fn a_reopened_item_shows_none() {
    let kernel = kernel();
    append(&kernel, "Fix the thing", &[]);
    close(&kernel, 1);
    reopen(&kernel, 1);
    assert!(
        stored_closed_at(&kernel, 1).is_empty(),
        "the reopen retracts it"
    );
    let item = item_json(&kernel, 1);
    assert_eq!(item["status"], "open");
    assert!(closed_at(&item).is_null(), "{item}");
    assert!(closed_at(&row(&list_json(&kernel), 1)).is_null());
    assert_eq!(closed_line(&kernel, 1), None);
}

/// ★ The JSON list carries each row's `closed_at`, the same value the item's own read does.
#[test]
fn the_list_carries_closed_at_per_item() {
    let kernel = kernel();
    append(&kernel, "Open one", &[]);
    append(&kernel, "Closed one", &[]);
    close(&kernel, 2);
    let rows = list_json(&kernel);
    assert!(closed_at(&row(&rows, 1)).is_null(), "{rows:?}");
    let listed = row(&rows, 2)["closed_at"].clone();
    assert!(listed.is_string(), "{rows:?}");
    assert_eq!(listed, item_json(&kernel, 2)["closed_at"]);
}

/// ★ The plain face of a closed item has a `closed:` line beside `filed:` and `updated:`.
#[test]
fn the_text_of_a_closed_item_has_a_closed_line() {
    let kernel = kernel();
    append(&kernel, "Fix the thing", &[]);
    close(&kernel, 1);
    let at = item_json(&kernel, 1)["closed_at"]
        .as_str()
        .unwrap()
        .to_string();
    let text = source(&kernel, "urn:iki:ledger:item:1", &[]);
    let lines: Vec<&str> = text.lines().collect();
    let updated = lines
        .iter()
        .position(|l| l.starts_with("  updated:"))
        .expect("an updated line");
    assert_eq!(lines[updated + 1], format!("  closed:   {at}"), "{text}");
}
