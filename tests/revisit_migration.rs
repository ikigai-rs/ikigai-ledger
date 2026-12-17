//! **The revisit-date migration** (ledger #4916): items of every shape, rerun, and the report.

mod common;

use common::*;
use ikigai_core::Capability;
use ikigai_ledger::revisit_migration::{migrate, scan_body, BodyDate, Outcome};

const DEFER: &str = "urn:iki:ledger:defer";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

fn deferred(kernel: &ikigai_core::Kernel, body: &str) -> String {
    let iri = append_iri(kernel, &format!("T\n\n{body}"), &[]);
    sink(kernel, DEFER, &[("item", &iri)]);
    iri
}

fn dates(kernel: &ikigai_core::Kernel, iri: &str) -> String {
    select(
        kernel,
        &format!("SELECT ?d WHERE {{ GRAPH ?g {{ <{iri}> <{NS}revisitBy> ?d }} }} ORDER BY ?d"),
    )
}

fn outcome(report: &ikigai_ledger::revisit_migration::Report, iri: &str) -> Outcome {
    report
        .rows
        .iter()
        .find(|r| r.item == iri)
        .unwrap()
        .outcome
        .clone()
}

#[test]
fn the_body_scan_finds_one_none_malformed_and_several() {
    assert_eq!(
        scan_body("x\n## Check by: 2026-12-20\ny"),
        BodyDate::One("2026-12-20".into())
    );
    assert_eq!(
        scan_body("Check by: 2026-12-20 (maybe)"),
        BodyDate::One("2026-12-20".into())
    );
    assert_eq!(scan_body("no date here"), BodyDate::None);
    assert!(matches!(
        scan_body("## Check by: soon"),
        BodyDate::Malformed(_)
    ));
    assert!(matches!(
        scan_body("## Check by: 2026-02-30"),
        BodyDate::Malformed(_)
    ));
    assert!(matches!(scan_body("## Check by:"), BodyDate::Malformed(_)));
    assert_eq!(
        scan_body("Check by: 2026-12-20\nCheck by: 2026-12-20"),
        BodyDate::Several(2)
    );
}

#[test]
fn every_shape_is_set_or_reported_and_a_rerun_changes_nothing() {
    let kernel = kernel();
    let one = deferred(&kernel, "## Check by: 2026-12-20");
    let none = deferred(&kernel, "nothing to see");
    let bad = deferred(&kernel, "## Check by: 2026-02-30");
    let two = deferred(&kernel, "## Check by: 2026-12-20\n## Check by: 2026-12-21");
    let agrees = deferred(&kernel, "## Check by: 2026-12-22");
    sink(
        &kernel,
        DEFER,
        &[("item", &agrees), ("revisit_by", "2026-12-22")],
    );
    let conflicting = deferred(&kernel, "## Check by: 2026-12-23");
    sink(
        &kernel,
        DEFER,
        &[("item", &conflicting), ("revisit_by", "2027-03-03")],
    );
    // Not deferred: untouched. Closed and deferred: untouched.
    let open_not_deferred = append_iri(&kernel, "T\n\n## Check by: 2026-12-24", &[]);
    let closed = deferred(&kernel, "## Check by: 2026-12-25");
    sink(
        &kernel,
        "urn:iki:ledger:close",
        &[("item", &closed), ("reason", "done")],
    );

    let report = block_on(migrate(&kernel, &Capability::root(), "default")).unwrap();
    assert_eq!(outcome(&report, &one), Outcome::Set("2026-12-20".into()));
    assert!(matches!(outcome(&report, &none), Outcome::Exception(w) if w.starts_with("no date")));
    assert!(matches!(outcome(&report, &bad), Outcome::Exception(w) if w.starts_with("malformed")));
    assert!(matches!(outcome(&report, &two), Outcome::Exception(w) if w.starts_with("two dates")));
    assert_eq!(
        outcome(&report, &agrees),
        Outcome::Agrees("2026-12-22".into())
    );
    assert_eq!(
        outcome(&report, &conflicting),
        Outcome::Exception("conflict: stored 2027-03-03, body 2026-12-23".into())
    );
    assert!(report
        .rows
        .iter()
        .all(|r| r.item != open_not_deferred && r.item != closed));
    assert!(dates(&kernel, &one).contains("2026-12-20"));
    for untouched in [&none, &bad, &two, &open_not_deferred, &closed] {
        assert!(!dates(&kernel, untouched).contains("2026-"), "{untouched}");
    }
    assert!(dates(&kernel, &conflicting).contains("2027-03-03"));
    assert!(!dates(&kernel, &conflicting).contains("2026-12-23"));
    // The body is never edited.
    assert!(source(&kernel, &one, &[]).contains("## Check by: 2026-12-20"));

    // A rerun is idempotent: what was set now agrees, the exceptions repeat, nothing is written.
    let before = select(&kernel, "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } }");
    let again = block_on(migrate(&kernel, &Capability::root(), "default")).unwrap();
    assert_eq!(outcome(&again, &one), Outcome::Agrees("2026-12-20".into()));
    assert_eq!(again.exceptions().count(), report.exceptions().count());
    assert_eq!(
        before,
        select(&kernel, "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } }")
    );
    assert!(report.plain().contains("for review"));
}

use futures::executor::block_on;
