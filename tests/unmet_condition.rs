//! The optional close-condition filter on items and count (ledger #4846).

mod common;
use common::*;

use ikigai_core::{Capability, Error, Kernel, Verb};
use serde_json::Value;

#[test]
fn no_close_condition_means_no_match() {
    let kernel = kernel();
    append(&kernel, "No declaration", &[]);
    let args = [("condition", "unmet"), ("as", "application/json")];
    for endpoint in ["items", "count"] {
        let answer = source(&kernel, &format!("urn:iki:ledger:{endpoint}"), &args);
        let doc: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(doc["total"], 0, "{endpoint}");
    }
}

fn check(
    kernel: &Kernel,
    filters: &[(&str, &str)],
    page: &[(&str, &str)],
    total: usize,
    numbers: &[u64],
) {
    let mut args = vec![("condition", "unmet")];
    args.extend_from_slice(filters);
    assert_eq!(
        source(kernel, "urn:iki:ledger:count", &args),
        format!("{total}\n")
    );
    args.push(("as", "application/json"));
    args.extend_from_slice(page);
    let doc: Value = serde_json::from_str(&source(kernel, "urn:iki:ledger:items", &args)).unwrap();
    assert_eq!(doc["total"], total, "{doc}");
    let actual: Vec<_> = doc["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["number"].as_u64().unwrap())
        .collect();
    assert_eq!(actual, numbers, "{doc}");
}

#[test]
fn conditions_narrow_the_match_before_sorting_counting_and_paging() {
    let k = kernel();
    for title in ["First", "Second", "Third", "Ready only", "No declaration"] {
        append(
            &k,
            &format!("{title}\n\nFind this body"),
            &[("labels", "team")],
        );
    }
    for n in 1..=3 {
        sink(
            &k,
            &format!("urn:iki:ledger:item:{n}:condition"),
            &[("content", CHILD_CONDITION)],
        );
    }
    sink(
        &k,
        "urn:iki:ledger:item:4:condition",
        &[("content", CHILD_CONDITION), ("when", "ready")],
    );
    check(
        &k,
        &[],
        &[("sort", "created"), ("offset", "1"), ("limit", "1")],
        3,
        &[2],
    );
    check(&k, &[], &[("sort", "number"), ("offset", "2")], 3, &[3]);
    check(&k, &[], &[("offset", "3")], 3, &[]);
    check(&k, &[("text", "Second"), ("labels", "team")], &[], 1, &[2]);
    check(
        &k,
        &[("text", "Find"), ("match", "body")],
        &[("sort", "number")],
        3,
        &[1, 2, 3],
    );
    sink(
        &k,
        "urn:iki:ledger:close",
        &[("item", "2"), ("reason", "wontfix")],
    );
    check(&k, &[], &[("sort", "number")], 2, &[1, 3]);
    check(&k, &[("status", "closed")], &[], 1, &[2]);
    check(
        &k,
        &[("status", "all")],
        &[("sort", "number")],
        3,
        &[1, 2, 3],
    );
    delete(&k, "urn:iki:ledger:item:1:condition", &[]);
    check(&k, &[], &[], 1, &[3]);
}

#[test]
fn a_union_checks_each_readable_graph_and_keeps_existing_faces() {
    let k = kernel();
    for ledger in ["alpha", "beta", "private"] {
        for title in ["Selected", "Other"] {
            sink(
                &k,
                &format!("urn:iki:ledger:{ledger}:append"),
                &[("content", &format!("{title}-{ledger}"))],
            );
        }
        sink(
            &k,
            &format!("urn:iki:ledger:{ledger}:item:1:condition"),
            &[("content", CHILD_CONDITION)],
        );
    }
    let cap = Capability::scoped([
        "urn:cap:ledger:read:alpha".to_string(),
        graph_read("alpha"),
        "urn:cap:ledger:read:beta".to_string(),
        graph_read("beta"),
    ]);
    let args = [("condition", "unmet"), ("ledgers", "alpha,private,beta")];
    assert_eq!(
        try_as(&k, &cap, Verb::Source, "urn:iki:ledger:count", &args).unwrap(),
        "2\n"
    );
    for face in ["application/json", "text/plain", "text/turtle"] {
        let mut args = args.to_vec();
        args.push(("as", face));
        let answer = try_as(&k, &cap, Verb::Source, "urn:iki:ledger:items", &args).unwrap();
        for title in ["Selected-alpha", "Selected-beta"] {
            assert!(answer.contains(title), "{answer}");
        }
        assert!(
            !answer.contains("Other-") && !answer.contains("private"),
            "{answer}"
        );
    }
}

#[test]
fn unknown_condition_is_refused_in_words() {
    let k = kernel();
    for endpoint in ["items", "count"] {
        for value in ["", "met", "ready", "UNMET"] {
            let error = try_verb(
                &k,
                Verb::Source,
                &format!("urn:iki:ledger:{endpoint}"),
                &[("condition", value)],
            )
            .unwrap_err();
            let Error::InvalidArgument { name, detail } = error else {
                panic!("{error}")
            };
            assert_eq!(name, "condition");
            assert_eq!(
                detail,
                "Use condition=unmet to find unmet close conditions or omit condition."
            );
        }
    }
}

#[test]
fn both_resources_advertise_the_filter() {
    let kernel = kernel();
    for endpoint in ["items", "count"] {
        let meta = ok(
            &kernel,
            Verb::Meta,
            &format!("urn:iki:ledger:{endpoint}"),
            &[],
        );
        assert!(
            meta.contains("\"condition\"") && meta.contains("\"unmet\""),
            "{meta}"
        );
    }
}
