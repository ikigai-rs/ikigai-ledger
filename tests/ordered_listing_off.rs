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
