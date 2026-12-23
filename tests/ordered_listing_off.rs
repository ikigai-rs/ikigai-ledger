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
    // `a_write_that_clears_the_marker_makes_cursors_refused`) takes today's path.
}

/// Rework 6, point 3: with the switch off a write to a live ledger graph is not a no-op for the
/// update. Its only addition is one clause, the marker's `DELETE WHERE`: 2 algebra nodes and
/// 146 bytes for the default ledger (143 and the ` ;` separator), measured here with the store's
/// own counter.
#[test]
fn a_write_with_the_switch_off_adds_only_the_markers_clear() {
    const G: &str = "urn:iki:ledger:graph:default";
    let kernel = kernel();
    append(&kernel, "Item 1", &[]);
    let clear = format!(
        "DELETE WHERE {{ GRAPH <{G}> {{ <{}> <{}> ?o }} }}",
        ikigai_ledger::order::marker("default"),
        ikigai_ledger::order::VALID
    );
    ikigai_ledger::order::test_hooks::record_updates();
    sink(
        &kernel,
        "urn:iki:ledger:comment",
        &[("item", "1"), ("content", "c"), ("author", "a")],
    );
    let sent = ikigai_ledger::order::test_hooks::recorded();
    assert_eq!(sent.len(), 1, "{sent:?}");
    let own = sent[0]
        .strip_suffix(&format!(" ;\n{clear}"))
        .expect("the update ends with the marker's clear");
    assert!(!own.contains(ikigai_ledger::order::VALID), "{own}");
    assert!(!own.contains(":order:"), "{own}");
    let nodes = |text: &str| {
        let update = spargebra::SparqlParser::new().parse_update(text).unwrap();
        ikigai_store::budget::measure_update(&update).nodes()
    };
    let added = nodes(&sent[0]) - nodes(own);
    eprintln!(
        "the switch off adds {added} algebra nodes, 1 operation and {} bytes",
        sent[0].len() - own.len()
    );
    assert_eq!(added, 2);
    assert_eq!(nodes(&clear), 2);
    assert_eq!(
        sent[0].len() - own.len(),
        clear.len() + 3,
        "the clause and its separator"
    );
    assert_eq!(clear.len(), 143);
}

/// The listings the 0.26.3 fixture serves, in `tests/fixtures/ledger-0.26.3.items.txt`: one
/// section per argument set, `## {args:?}` then the answer. `ordered_listing.rs` compares its
/// switch-on kernel against the same file (rework 6 point 5).
fn fixture_listings(kernel: &ikigai_core::Kernel) -> String {
    let mut out = String::new();
    for args in [
        vec![],
        vec![("limit", "1")],
        vec![("status", "all")],
        vec![("sort", "created")],
        vec![("as", "application/json")],
    ] {
        out.push_str(&format!("## {args:?}\n"));
        out.push_str(&source(kernel, "urn:iki:ledger:items", &args));
        out.push('\n');
    }
    out
}

/// Rework 6, point 5: with the switch off, the 0.26.3 fixture serves exactly the expected text.
#[test]
fn the_0_26_3_fixture_serves_the_expected_text_with_the_switch_off() {
    let kernel = kernel();
    ok(
        &kernel,
        ikigai_core::Verb::Sink,
        "urn:iki:store:load",
        &[
            ("content", include_str!("fixtures/ledger-0.26.3.nq")),
            ("format", "application/n-quads"),
        ],
    );
    let got = fixture_listings(&kernel);
    assert_eq!(got, include_str!("fixtures/ledger-0.26.3.items.txt"));
}
