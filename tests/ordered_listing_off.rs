//! The switch OFF (the default): nothing a host serves changes (ledger #4995).

mod common;
use common::*;

#[test]
fn switch_off_serves_today_and_no_cursor() {
    let kernel = kernel();
    for i in 1..=8 {
        append(&kernel, &format!("Item {i}"), &[]);
    }
    let page = source(
        &kernel,
        "urn:iki:ledger:items",
        &[("as", "application/json"), ("limit", "3")],
    );
    assert!(!page.contains("\"cursor\""), "{page}");
    let plain = source(&kernel, "urn:iki:ledger:items", &[("limit", "3")]);
    assert!(plain.contains("pass offset=3"), "{plain}");
    // cursor= is refused, not ignored: nothing here issued one.
    assert!(try_verb(
        &kernel,
        ikigai_core::Verb::Source,
        "urn:iki:ledger:items",
        &[("cursor", "00")]
    )
    .is_err());
    // A write leaves no marker behind and adds no quad: the store holds no projection.
    let q = "SELECT ?s WHERE { GRAPH ?g { ?s ?p ?o . FILTER(CONTAINS(STR(?s), \":order:\")) } }";
    assert!(select(&kernel, q).contains("\"bindings\":[]"));
}

/// A write with the switch OFF still clears a backfilled marker, so turning the switch on later
/// cannot serve a stale projection as exact.
#[test]
fn a_write_with_the_switch_off_clears_a_backfilled_marker() {
    use ikigai_store::DurableStore;
    const G: &str = "urn:iki:ledger:graph:default";
    let store = DurableStore::in_memory().unwrap();
    let kernel = kernel_over(store.clone());
    for i in 1..=4 {
        append(&kernel, &format!("Item {i}"), &[]);
    }
    let marker = format!(
        "INSERT DATA {{ GRAPH <{G}> {{ <{}> <{}> \"1\" }} }}",
        ikigai_ledger::order::marker("default"),
        ikigai_ledger::order::VALID
    );
    sink(
        &kernel,
        "urn:iki:store:update",
        &[("content", &marker), ("graph", G)],
    );
    let has = |k: &ikigai_core::Kernel| {
        let q = format!(
            "ASK {{ GRAPH <{G}> {{ ?s <{}> ?o }} }}",
            ikigai_ledger::order::VALID
        );
        source(k, "urn:iki:store:select", &[("query", &q), ("graph", G)]).contains("true")
    };
    assert!(has(&kernel));
    append(&kernel, "Another", &[]);
    assert!(!has(&kernel));
    // With the marker gone, a host that turns the switch on later (ordered_listing.rs
    // `a_rare_writer_clears_the_marker_and_cursors_are_refused`) takes today's path.
}
