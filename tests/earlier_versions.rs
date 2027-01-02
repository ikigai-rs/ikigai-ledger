//! **An item keeps its earlier title and body** (ledger #5754).
//!
//! Until this release an edit replaced `dcterms:title` and `ledger:body` and its event named
//! only the fields, so text an edit dropped by mistake was gone. Each test here fails on 0.28.6:
//! there `…:item:{id}:version` does not resolve and no `ledger:EarlierText` is written.

mod common;

use common::*;
use ikigai_core::{Capability, Kernel, Verb};
use ikigai_store::DurableStore;

const LEDGER: &str = "acme";
const LIVE: &str = "urn:iki:ledger:graph:acme";
const DELETED: &str = "urn:iki:ledger:graph:acme:deleted";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

fn at(resource: &str) -> String {
    format!("urn:iki:ledger:{LEDGER}:{resource}")
}

fn edit(kernel: &Kernel, content: &str) {
    sink(kernel, &at("item:1"), &[("content", content)]);
}

fn versions(kernel: &Kernel) -> serde_json::Value {
    serde_json::from_str(&source(
        kernel,
        &at("item:1:version"),
        &[("as", "application/json")],
    ))
    .expect("the list answers JSON")
}

fn ids(kernel: &Kernel) -> Vec<u64> {
    versions(kernel)["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_u64().unwrap())
        .collect()
}

fn version(kernel: &Kernel, id: u64) -> String {
    source(kernel, &at(&format!("item:1:version:id:{id}")), &[])
}

fn count(kernel: &Kernel, graph: &str) -> usize {
    let json: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &format!("SELECT ?n WHERE {{ GRAPH <{graph}> {{ ?n a <{NS}EarlierText> }} }}"),
    ))
    .unwrap();
    json["results"]["bindings"].as_array().unwrap().len()
}

fn filed(kernel: Kernel, content: &str) -> Kernel {
    sink(&kernel, &at("append"), &[("content", content)]);
    kernel
}

#[test]
fn an_edit_of_title_body_or_both_keeps_one_version_and_the_same_text_again_keeps_none() {
    let kernel = filed(kernel(), "First title\n\nFirst body");
    edit(&kernel, "Second title\n\nFirst body"); // title only
    edit(&kernel, "Second title\n\nSecond body"); // body only
    edit(&kernel, "Third title\n\nThird body"); // both
    edit(&kernel, "Third title\n\nThird body"); // neither
    let listed = versions(&kernel);
    let fields: Vec<Vec<String>> = listed["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            v["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap().to_string())
                .collect()
        })
        .collect();
    assert_eq!(
        fields,
        vec![
            vec!["title".to_string()],
            vec!["body".to_string()],
            vec!["title".to_string(), "body".to_string()],
        ]
    );
    // A chain: each version holds what the edit before it wrote.
    let ids = ids(&kernel);
    assert_eq!(version(&kernel, ids[0]), "First title\n\nFirst body\n");
    assert_eq!(version(&kernel, ids[1]), "Second title\n\nFirst body\n");
    assert_eq!(version(&kernel, ids[2]), "Second title\n\nSecond body\n");
    // followed_by names the next version, and the last names the item.
    let list = listed["versions"].as_array().unwrap();
    assert_eq!(list[0]["followed_by"], list[1]["name"]);
    assert!(list[2]["followed_by"]
        .as_str()
        .unwrap()
        .starts_with("urn:iki:ledger:acme:item:"));
    assert_eq!(listed["edits_before_upgrade"], 0);
}

#[test]
fn an_item_filed_without_a_body_keeps_a_version_with_none() {
    let kernel = filed(kernel(), "Only a title");
    edit(&kernel, "Only a title\n\nNow a body");
    let ids = ids(&kernel);
    assert_eq!(ids.len(), 1);
    assert_eq!(version(&kernel, ids[0]), "Only a title\n");
}

#[test]
fn a_priority_revision_or_about_edit_keeps_no_version() {
    let kernel = filed(kernel(), "Title\n\nBody");
    sink(&kernel, &at("item:1"), &[("priority", "2")]);
    sink(&kernel, &at("item:1"), &[("revision", "abc123")]);
    sink(&kernel, &at("item:1"), &[("about", "urn:example:thing")]);
    assert!(ids(&kernel).is_empty());
    assert_eq!(
        source(&kernel, &at("item:1:version"), &[]),
        "acme#1 has no earlier versions\n"
    );
}

#[test]
fn a_version_sinks_back_into_the_item_as_an_ordinary_edit() {
    let kernel = filed(kernel(), "Title\n\nLine one\nLine two");
    edit(&kernel, "Title\n\nLine one");
    let id = ids(&kernel)[0];
    let kept = version(&kernel, id);
    edit(&kernel, &kept);
    let item = source(&kernel, &at("item:1"), &[]);
    assert!(item.contains("Line two"), "{item}");
    assert_eq!(
        ids(&kernel).len(),
        2,
        "going back is an edit, and keeps one too"
    );
}

#[test]
fn searches_and_reads_never_show_the_earlier_text() {
    let kernel = filed(kernel(), "Title\n\nthe zanzibar secret");
    edit(&kernel, "Title\n\nnothing to see");
    for (resource, args) in [
        ("items", vec![("text", "zanzibar")]),
        ("items", vec![("search", "zanzibar")]),
        ("items", vec![("phrase", "zanzibar secret")]),
        ("items", vec![]),
        ("next", vec![]),
        ("item:1", vec![]),
    ] {
        let answer = try_verb(&kernel, Verb::Source, &at(resource), &args)
            .map(|body| body.contains("zanzibar"));
        assert!(
            !answer.unwrap_or(false),
            "{resource} {args:?} shows the earlier text"
        );
    }
    let json: serde_json::Value = serde_json::from_str(&select(
        &kernel,
        &format!(
            "SELECT ?s WHERE {{ GRAPH <{LIVE}> {{ ?s <{NS}body> ?b FILTER(CONTAINS(?b, \"zanzibar\")) }} }}"
        ),
    ))
    .unwrap();
    assert!(json["results"]["bindings"].as_array().unwrap().is_empty());
}

#[test]
fn history_is_unchanged_by_a_kept_version() {
    let kernel = filed(kernel(), "Title\n\nthe zanzibar secret");
    edit(&kernel, "Title\n\nnothing to see");
    let history = source(
        &kernel,
        &at("item:1:history"),
        &[("as", "application/json")],
    );
    assert!(!history.contains("zanzibar"), "{history}");
}

#[test]
fn erase_needs_the_purge_grant_removes_the_text_and_keeps_a_mark() {
    let kernel = filed(kernel(), "Title\n\nthe zanzibar secret");
    edit(&kernel, "Title\n\nnothing to see");
    let id = ids(&kernel)[0];
    let one = at(&format!("item:1:version:id:{id}"));
    // A reader with the read grants lists and reads, and cannot erase.
    let reader = Capability::scoped([format!("urn:cap:ledger:read:{LEDGER}"), graph_read(LEDGER)]);
    try_as(&kernel, &reader, Verb::Source, &at("item:1:version"), &[]).expect("a reader lists");
    try_as(&kernel, &reader, Verb::Source, &one, &[]).expect("a reader reads a version");
    assert!(try_as(&kernel, &reader, Verb::Delete, &one, &[]).is_err());
    // A writer without the purge right cannot erase either.
    let writer = Capability::scoped([
        format!("urn:cap:ledger:read:{LEDGER}"),
        format!("urn:cap:ledger:write:{LEDGER}"),
        format!("urn:cap:ledger:delete:{LEDGER}"),
        graph_read(LEDGER),
        graph_write(LEDGER),
    ]);
    assert!(try_as(&kernel, &writer, Verb::Delete, &one, &[]).is_err());
    assert!(try_as(&kernel, &writer, Verb::Delete, &at("item:1:version"), &[]).is_err());
    // The purge grant erases; twice answers as once.
    let purger = Capability::scoped([
        format!("urn:cap:ledger:read:{LEDGER}"),
        format!("urn:cap:ledger:purge:{LEDGER}"),
        graph_read(LEDGER),
        graph_write(LEDGER),
    ]);
    let first = try_as(&kernel, &purger, Verb::Delete, &one, &[]).expect("erase");
    let second = try_as(&kernel, &purger, Verb::Delete, &one, &[]).expect("erase again");
    assert_eq!(first, second);
    let refused = try_verb(&kernel, Verb::Source, &one, &[]).unwrap_err();
    assert!(refused.to_string().contains("was erased"), "{refused}");
    let listed = versions(&kernel);
    assert_eq!(listed["versions"][0]["erased"], true);
    assert_eq!(listed["versions"][0]["size"], 0);
    assert_eq!(count(&kernel, LIVE), 1, "the node stays as the mark");
    let json: serde_json::Value = serde_json::from_str(&select(
        &kernel,
        &format!("SELECT ?t WHERE {{ GRAPH <{LIVE}> {{ ?n <{NS}earlierBody> ?t }} }}"),
    ))
    .unwrap();
    assert!(json["results"]["bindings"].as_array().unwrap().is_empty());
}

#[test]
fn a_delete_archives_the_versions_and_a_purge_destroys_them() {
    let kernel = filed(kernel(), "Title\n\nthe zanzibar secret");
    edit(&kernel, "Title\n\nnothing to see");
    assert_eq!(count(&kernel, LIVE), 1);
    delete(&kernel, &at("item:1"), &[("reason", "test")]);
    assert_eq!(count(&kernel, LIVE), 0);
    assert_eq!(
        count(&kernel, DELETED),
        1,
        "a delete keeps the version with the item"
    );
    delete(&kernel, &at("purge"), &[("content", "#1")]);
    assert_eq!(count(&kernel, LIVE), 0);
    assert_eq!(
        count(&kernel, DELETED),
        0,
        "a purge destroys it with the item"
    );
}

#[test]
fn a_live_item_purged_takes_its_versions() {
    let kernel = filed(kernel(), "Title\n\nthe zanzibar secret");
    edit(&kernel, "Title\n\nnothing to see");
    delete(&kernel, &at("purge"), &[("content", "#1")]);
    assert_eq!(count(&kernel, LIVE), 0);
    assert_eq!(count(&kernel, DELETED), 0);
}

#[test]
fn an_edit_before_the_upgrade_is_counted_and_kept_nothing() {
    let kernel = filed(kernel(), "Title\n\nBody");
    edit(&kernel, "Title\n\nBody two");
    // As 0.28.6 wrote it: an edit event naming the body, and no kept text.
    let update = format!(
        "DELETE {{ GRAPH <{LIVE}> {{ ?n ?p ?o }} }} WHERE {{ GRAPH <{LIVE}> {{ ?n a <{NS}EarlierText> ; ?p ?o }} }}"
    );
    sink(
        &kernel,
        "urn:iki:store:graph-update",
        &[("graph", LIVE), ("content", &update)],
    );
    let listed = versions(&kernel);
    assert!(listed["versions"].as_array().unwrap().is_empty());
    assert_eq!(listed["edits_before_upgrade"], 1);
    assert!(source(&kernel, &at("item:1:version"), &[])
        .contains("1 earlier edit of the title or body kept no text"));
}

#[test]
fn rocksdb_keeps_and_reads_versions() {
    let path = std::env::temp_dir().join(format!(
        "ikigai-ledger-test-earlier-versions-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    let kernel = filed(
        kernel_over(DurableStore::open(&path).unwrap()),
        "Title\n\nOld body",
    );
    edit(&kernel, "Title\n\nNew body");
    let id = ids(&kernel)[0];
    assert_eq!(version(&kernel, id), "Title\n\nOld body\n");
    drop(kernel);
    let _ = std::fs::remove_dir_all(&path);
}
