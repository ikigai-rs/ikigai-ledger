//! **Revisit dates on deferred items** (ledger #4916, `docs/design/deferred-revisit.md`): the
//! `revisit_by=` date on the defer Sink and its `if_revisit_by=` compare-and-set, and the
//! `deferred=due|undated|uncheckable` listings with an explicit `as_of=`.

mod common;

use common::*;
use ikigai_core::{Error, Verb};

const DEFER: &str = "urn:iki:ledger:defer";
const ITEMS: &str = "urn:iki:ledger:items";
const COUNT: &str = "urn:iki:ledger:count";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

fn stored(kernel: &ikigai_core::Kernel) -> String {
    select(
        kernel,
        &format!("SELECT ?i ?d WHERE {{ GRAPH ?g {{ ?i <{NS}revisitBy> ?d }} }} ORDER BY ?i ?d"),
    )
}

fn raw(kernel: &ikigai_core::Kernel, triple: &str) {
    sink(
        kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!("INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ {triple} }} }}"),
        )],
    );
}

fn listing(kernel: &ikigai_core::Kernel, args: &[(&str, &str)]) -> String {
    source(kernel, ITEMS, args)
}

fn conflict(result: Result<String, Error>) -> String {
    match result {
        Err(Error::Conflict(text)) => text,
        other => panic!("expected Conflict, got {other:?}"),
    }
}

#[test]
fn a_date_is_set_replaced_kept_and_cleared_on_resume() {
    let kernel = kernel();
    let a = append(&kernel, "A", &[]);
    let answer = sink(
        &kernel,
        DEFER,
        &[("item", &a), ("revisit_by", "2026-12-20")],
    );
    assert!(
        answer.contains("deferred, to revisit by 2026-12-20"),
        "{answer}"
    );
    assert!(stored(&kernel).contains("2026-12-20"));
    // Omitted: kept, also on a repeated Sink.
    sink(&kernel, DEFER, &[("item", &a)]);
    assert!(stored(&kernel).contains("2026-12-20"));
    // Supplied: replaced, never two values.
    sink(
        &kernel,
        DEFER,
        &[("item", &a), ("revisit_by", "2027-01-05")],
    );
    let now = stored(&kernel);
    assert!(
        now.contains("2027-01-05") && !now.contains("2026-12-20"),
        "{now}"
    );
    // Resume clears it, so a later deferral cannot inherit it.
    delete(&kernel, DEFER, &[("item", &a)]);
    assert!(!stored(&kernel).contains("2027-01-05"));
    sink(&kernel, DEFER, &[("item", &a)]);
    assert!(!stored(&kernel).contains("2027-01-05"));
}

#[test]
fn a_malformed_date_is_refused_naming_the_argument_and_writes_nothing() {
    let kernel = kernel();
    let a = append(&kernel, "A", &[]);
    for bad in [
        "2026-02-30",
        "2026-7-1",
        "tomorrow",
        "2026-12-20T00:00:00Z",
        "2026-13-01",
    ] {
        match try_verb(
            &kernel,
            Verb::Sink,
            DEFER,
            &[("item", &a), ("revisit_by", bad)],
        ) {
            Err(Error::InvalidArgument { name, .. }) => assert_eq!(name, "revisit_by", "{bad}"),
            other => panic!("{bad}: {other:?}"),
        }
    }
    assert!(!listing(&kernel, &[("deferred", "only")]).contains("#1"));
    // The leap day is a date.
    sink(
        &kernel,
        DEFER,
        &[("item", &a), ("revisit_by", "2028-02-29")],
    );
}

#[test]
fn the_compare_and_set_matches_mismatches_and_reruns() {
    let kernel = kernel();
    let a = append(&kernel, "A", &[]);
    let args = |by: &'static str, expect: &'static str| {
        vec![
            ("item", a.clone()),
            ("revisit_by", by.to_string()),
            ("if_revisit_by", expect.to_string()),
        ]
    };
    let run = |kernel: &ikigai_core::Kernel, by, expect| {
        let owned = args(by, expect);
        let borrowed: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
        try_verb(kernel, Verb::Sink, DEFER, &borrowed)
    };
    // none vs no date: written.
    run(&kernel, "2026-12-20", "none").unwrap();
    assert!(stored(&kernel).contains("2026-12-20"));
    // A rerun of the same write: the stored date equals the requested one, so success, and no
    // second value.
    run(&kernel, "2026-12-20", "none").unwrap();
    // none vs a stored date: refused, naming both, nothing written.
    let text = conflict(run(&kernel, "2027-02-01", "none"));
    assert!(
        text.contains("2026-12-20") && text.contains("none"),
        "{text}"
    );
    assert!(!stored(&kernel).contains("2027-02-01"));
    // A date vs a different date.
    let text = conflict(run(&kernel, "2027-02-01", "2026-11-11"));
    assert!(
        text.contains("2026-12-20") && text.contains("2026-11-11"),
        "{text}"
    );
    // The matching date: written.
    run(&kernel, "2027-02-01", "2026-12-20").unwrap();
    let now = stored(&kernel);
    assert!(
        now.contains("2027-02-01") && !now.contains("2026-12-20"),
        "{now}"
    );
    // A refused write records no event and no stamp.
    let history = source(
        &kernel,
        &format!("urn:iki:ledger:item:{}:history", a.trim_start_matches('#')),
        &[],
    );
    assert_eq!(history.matches("defer").count(), 2, "{history}");
}

#[test]
fn the_precondition_is_validated_and_needs_a_date() {
    let kernel = kernel();
    let a = append(&kernel, "A", &[]);
    for args in [
        vec![("item", a.as_str()), ("if_revisit_by", "none")],
        vec![
            ("item", a.as_str()),
            ("revisit_by", "2026-12-20"),
            ("if_revisit_by", "soon"),
        ],
    ] {
        match try_verb(&kernel, Verb::Sink, DEFER, &args) {
            Err(Error::InvalidArgument { name, .. }) => assert_eq!(name, "if_revisit_by"),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn due_is_inclusive_dated_open_and_deferred_and_never_resumes() {
    let kernel = kernel();
    let past = append(&kernel, "past", &[]);
    let today = append(&kernel, "today", &[]);
    let future = append(&kernel, "future", &[]);
    let undated = append(&kernel, "undated", &[]);
    let plain = append_iri(&kernel, "plain", &[]);
    let closed = append(&kernel, "closed", &[]);
    sink(
        &kernel,
        DEFER,
        &[("item", &past), ("revisit_by", "2026-12-01")],
    );
    sink(
        &kernel,
        DEFER,
        &[("item", &today), ("revisit_by", "2026-12-11")],
    );
    sink(
        &kernel,
        DEFER,
        &[("item", &future), ("revisit_by", "2026-12-12")],
    );
    sink(&kernel, DEFER, &[("item", &undated)]);
    sink(
        &kernel,
        DEFER,
        &[("item", &closed), ("revisit_by", "2026-12-01")],
    );
    sink(
        &kernel,
        "urn:iki:ledger:close",
        &[("item", &closed), ("reason", "done")],
    );
    // A date without a deferral is ignored.
    raw(
        &kernel,
        &format!(
            "<{plain}> <{NS}revisitBy> \"2026-01-01\"^^<http://www.w3.org/2001/XMLSchema#date> ."
        ),
    );
    let due = listing(&kernel, &[("deferred", "due"), ("as_of", "2026-12-11")]);
    assert!(due.contains("past") && due.contains("today"), "{due}");
    assert!(
        !due.contains("future") && !due.contains("undated") && !due.contains("plain"),
        "{due}"
    );
    assert!(!due.contains("closed"), "{due}");
    assert_eq!(
        source(
            &kernel,
            COUNT,
            &[("deferred", "due"), ("as_of", "2026-12-11")]
        )
        .trim(),
        "2"
    );
    // A later day is a different request with a different answer.
    let later = listing(&kernel, &[("deferred", "due"), ("as_of", "2026-12-12")]);
    assert!(later.contains("future"), "{later}");
    // Undated lists the one undated item, never as due.
    let undated_list = listing(&kernel, &[("deferred", "undated")]);
    assert!(
        undated_list.contains("undated") && !undated_list.contains("past"),
        "{undated_list}"
    );
    assert_eq!(
        source(&kernel, COUNT, &[("deferred", "undated")]).trim(),
        "1"
    );
    // Due items stay deferred and out of next.
    let next = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(!next.contains("past") && !next.contains("today"), "{next}");
    assert!(listing(&kernel, &[("deferred", "only")]).contains("past"));
}

#[test]
fn as_of_is_required_strict_and_only_for_due() {
    let kernel = kernel();
    for (args, name) in [
        (vec![("deferred", "due")], "as_of"),
        (vec![("deferred", "due"), ("as_of", "2026-02-30")], "as_of"),
        (
            vec![("deferred", "undated"), ("as_of", "2026-12-11")],
            "as_of",
        ),
        (vec![("as_of", "2026-12-11")], "as_of"),
        (
            vec![
                ("deferred", "due"),
                ("as_of", "2026-12-11"),
                ("status", "all"),
            ],
            "status",
        ),
    ] {
        for iri in [ITEMS, COUNT] {
            match try_verb(&kernel, Verb::Source, iri, &args) {
                Err(Error::InvalidArgument { name: got, .. }) => assert_eq!(got, name, "{args:?}"),
                other => panic!("{iri} {args:?}: {other:?}"),
            }
        }
    }
}

#[test]
fn a_malformed_or_doubled_date_is_uncheckable_never_due_and_never_undated() {
    let kernel = kernel();
    let doubled = append_iri(&kernel, "doubled", &[]);
    let bad = append_iri(&kernel, "bad", &[]);
    let fine = append_iri(&kernel, "fine", &[]);
    for (item, date) in [
        (&doubled, "2026-01-01"),
        (&bad, "2026-01-01"),
        (&fine, "2026-01-01"),
    ] {
        sink(&kernel, DEFER, &[("item", item), ("revisit_by", date)]);
    }
    let subject = |iri: &str| format!("<{iri}>");
    raw(
        &kernel,
        &format!(
            "{} <{NS}revisitBy> \"2026-01-02\"^^<http://www.w3.org/2001/XMLSchema#date> .",
            subject(&doubled)
        ),
    );
    // A hand edit: a date-shaped string of the wrong type.
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "DELETE WHERE {{ GRAPH ?g {{ {} <{NS}revisitBy> ?d }} }}",
                subject(&bad)
            ),
        )],
    );
    raw(
        &kernel,
        &format!("{} <{NS}revisitBy> \"soon\" .", subject(&bad)),
    );
    let due = listing(&kernel, &[("deferred", "due"), ("as_of", "2030-01-01")]);
    assert!(
        due.contains("fine") && !due.contains("doubled") && !due.contains("bad"),
        "{due}"
    );
    let unchecked = listing(&kernel, &[("deferred", "uncheckable")]);
    assert!(
        unchecked.contains("doubled") && unchecked.contains("bad") && !unchecked.contains("fine"),
        "{unchecked}"
    );
    let undated = listing(&kernel, &[("deferred", "undated")]);
    assert!(
        !undated.contains("doubled") && !undated.contains("bad"),
        "{undated}"
    );
    assert_eq!(
        source(&kernel, COUNT, &[("deferred", "uncheckable")]).trim(),
        "2"
    );
}

#[test]
fn an_impossible_calendar_date_is_uncheckable_never_due() {
    let kernel = kernel();
    let cases = [
        ("febthirty", "2026-02-30"),
        ("monththirteen", "2026-13-01"),
        ("leapday", "2028-02-29"),
        ("centuryskip", "2100-02-29"),
        ("leapcentury", "2000-02-29"),
    ];
    for (title, date) in cases {
        let item = append_iri(&kernel, title, &[]);
        // Deferred with no date through the Sink (which refuses these dates), then the date
        // written straight into the store, as an older host or a hand edit could.
        sink(&kernel, DEFER, &[("item", &item)]);
        raw(
            &kernel,
            &format!(
                "<{item}> <{NS}revisitBy> \"{date}\"^^<http://www.w3.org/2001/XMLSchema#date> ."
            ),
        );
    }
    let due = listing(&kernel, &[("deferred", "due"), ("as_of", "2200-01-01")]);
    assert!(
        due.contains("leapday") && due.contains("leapcentury"),
        "{due}"
    );
    assert!(
        !due.contains("febthirty")
            && !due.contains("monththirteen")
            && !due.contains("centuryskip"),
        "{due}"
    );
    let unchecked = listing(&kernel, &[("deferred", "uncheckable")]);
    assert!(
        unchecked.contains("febthirty")
            && unchecked.contains("monththirteen")
            && unchecked.contains("centuryskip"),
        "{unchecked}"
    );
    assert!(
        !unchecked.contains("leapday") && !unchecked.contains("leapcentury"),
        "{unchecked}"
    );
    assert_eq!(
        source(&kernel, COUNT, &[("deferred", "uncheckable")]).trim(),
        "3"
    );
    assert_eq!(
        source(
            &kernel,
            COUNT,
            &[("deferred", "due"), ("as_of", "2200-01-01")]
        )
        .trim(),
        "2"
    );
}

#[test]
fn a_fresh_deferral_clears_a_date_an_older_resume_left_behind() {
    let kernel = kernel();
    let a = append_iri(&kernel, "leftover", &[]);
    sink(
        &kernel,
        DEFER,
        &[("item", &a), ("revisit_by", "2026-12-20")],
    );
    // An older host resumed the item by removing only the flag, not the date.
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!("DELETE WHERE {{ GRAPH ?g {{ <{a}> <{NS}deferred> ?d }} }}"),
        )],
    );
    assert!(stored(&kernel).contains("2026-12-20"));
    sink(&kernel, DEFER, &[("item", &a)]);
    assert!(
        !stored(&kernel).contains("2026-12-20"),
        "{}",
        stored(&kernel)
    );
    let undated = listing(&kernel, &[("deferred", "undated")]);
    assert!(undated.contains("leftover"), "{undated}");
    let due = listing(&kernel, &[("deferred", "due"), ("as_of", "2030-01-01")]);
    assert!(!due.contains("leftover"), "{due}");
    // A repeated deferral of an item that IS deferred still keeps its date.
    sink(
        &kernel,
        DEFER,
        &[("item", &a), ("revisit_by", "2027-03-01")],
    );
    sink(&kernel, DEFER, &[("item", &a)]);
    assert!(stored(&kernel).contains("2027-03-01"));
}

fn narrow(verbs: &[&str]) -> ikigai_core::Capability {
    let mut scopes: Vec<String> = verbs
        .iter()
        .map(|verb| format!("urn:cap:ledger:{verb}:default"))
        .collect();
    scopes.push(graph_read("default"));
    scopes.push(graph_write("default"));
    ikigai_core::Capability::scoped(scopes)
}

#[test]
fn the_grants_the_design_names_are_the_ones_enforced() {
    let kernel = kernel();
    let a = append(&kernel, "A", &[]);
    let (reader, writer) = (narrow(&["read"]), narrow(&["write"]));
    let defer = |capability: &ikigai_core::Capability, extra: &[(&str, &str)]| {
        let mut args = vec![("item", a.as_str())];
        args.extend_from_slice(extra);
        try_as(&kernel, capability, Verb::Sink, DEFER, &args)
    };
    // The defer Sink, with its date and its precondition, is `write:`.
    assert!(defer(&reader, &[("revisit_by", "2026-12-20")]).is_err());
    assert!(defer(
        &reader,
        &[("revisit_by", "2026-12-20"), ("if_revisit_by", "none")]
    )
    .is_err());
    defer(
        &writer,
        &[("revisit_by", "2026-12-20"), ("if_revisit_by", "none")],
    )
    .unwrap();
    // The resume is `write:`.
    assert!(try_as(&kernel, &reader, Verb::Delete, DEFER, &[("item", &a)]).is_err());
    // The review listings and their counts are `read:`.
    for args in [
        vec![("deferred", "due"), ("as_of", "2026-12-20")],
        vec![("deferred", "undated")],
        vec![("deferred", "uncheckable")],
    ] {
        for iri in [ITEMS, COUNT] {
            try_as(&kernel, &reader, Verb::Source, iri, &args).unwrap();
            assert!(
                try_as(&kernel, &writer, Verb::Source, iri, &args).is_err(),
                "{iri} {args:?}"
            );
        }
    }
    delete_as(&kernel, &writer, &a);
}

fn delete_as(kernel: &ikigai_core::Kernel, capability: &ikigai_core::Capability, item: &str) {
    try_as(kernel, capability, Verb::Delete, DEFER, &[("item", item)]).unwrap();
}
