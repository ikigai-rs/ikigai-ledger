mod common;
use common::*;

#[test]
fn future_boundary_excludes_existing_items() {
    let k = kernel();
    append(&k, "existing", &[]);
    for name in ["modified_since", "created_since"] {
        for endpoint in ["urn:iki:ledger:items", "urn:iki:ledger:count"] {
            let body = source(
                &k,
                endpoint,
                &[(name, "2099-01-01T00:00:00Z"), ("as", "application/json")],
            );
            let json: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(json["total"], 0, "{endpoint} {name}");
        }
    }
}

fn json(k: &ikigai_core::Kernel, endpoint: &str, args: &[(&str, &str)]) -> serde_json::Value {
    let mut all = args.to_vec();
    all.push(("as", "application/json"));
    serde_json::from_str(&source(k, endpoint, &all)).unwrap()
}

#[test]
fn boundaries_compose_with_filters_union_and_paging() {
    let k = kernel();
    for (ledger, title, label) in [
        ("alpha", "old", "hot"),
        ("alpha", "boundary", "hot"),
        ("beta", "later", "hot"),
        ("beta", "cold", "cold"),
    ] {
        sink(
            &k,
            &format!("urn:iki:ledger:{ledger}:append"),
            &[("content", title), ("labels", label)],
        );
    }
    let all = json(
        &k,
        "urn:iki:ledger:items",
        &[("ledgers", "alpha,beta"), ("status", "all")],
    );
    let boundary = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["title"] == "boundary")
        .unwrap();
    for field in ["created", "modified"] {
        let date = boundary[field].as_str().unwrap();
        let name = if field == "created" {
            "created_since"
        } else {
            "modified_since"
        };
        let args = [
            ("ledgers", "alpha,beta"),
            ("status", "open"),
            ("labels", "hot"),
            (name, date),
        ];
        let listing = json(&k, "urn:iki:ledger:items", &args);
        assert_eq!(listing["total"], 2, "{listing}");
        let titles: Vec<_> = listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["title"].as_str().unwrap())
            .collect();
        assert!(
            titles.contains(&"boundary") && titles.contains(&"later"),
            "{listing}"
        );
        assert_eq!(
            json(&k, "urn:iki:ledger:count", &args)["total"],
            listing["total"]
        );
        let mut paged = args.to_vec();
        paged.extend_from_slice(&[("sort", "created"), ("limit", "1"), ("offset", "1")]);
        let page = json(&k, "urn:iki:ledger:items", &paged);
        assert_eq!(page["total"], 2);
        assert_eq!(page["items"][0]["title"], "later");
    }
}

#[test]
fn closing_moves_modified_but_open_view_drops_the_row() {
    let k = kernel();
    append(&k, "closing", &[("labels", "hot")]);
    let before = json(&k, "urn:iki:ledger:items", &[]);
    let old = before["items"][0]["modified"].as_str().unwrap();
    sink(
        &k,
        "urn:iki:ledger:close",
        &[("item", "#1"), ("reason", "done"), ("content", "finished")],
    );
    let closed = json(&k, "urn:iki:ledger:items", &[("status", "all")]);
    let changed = closed["items"][0]["modified"].as_str().unwrap();
    assert!(changed > old);
    for status in ["open", "all", "closed"] {
        let args = [
            ("status", status),
            ("labels", "hot"),
            ("modified_since", changed),
        ];
        let listing = json(&k, "urn:iki:ledger:items", &args);
        let expected = if status == "open" { 0 } else { 1 };
        assert_eq!(listing["total"], expected);
        assert_eq!(json(&k, "urn:iki:ledger:count", &args)["total"], expected);
    }
}

#[test]
fn invalid_dates_are_refused_by_both_endpoints() {
    use ikigai_core::{Error, Verb};
    let k = kernel();
    for endpoint in ["urn:iki:ledger:items", "urn:iki:ledger:count"] {
        for name in ["created_since", "modified_since"] {
            for date in ["tomorrow", "2026-02-30T00:00:00Z", ""] {
                assert!(
                    matches!(try_verb(&k, Verb::Source, endpoint, &[(name, date)]), Err(Error::InvalidArgument { name: n, .. }) if n == name)
                );
            }
        }
    }
}

#[test]
fn both_boundaries_compose_and_metadata_declares_them() {
    use ikigai_core::Verb;
    let k = kernel();
    append(&k, "first", &[]);
    append(&k, "second", &[]);
    let all = json(&k, "urn:iki:ledger:items", &[]);
    let second = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["title"] == "second")
        .unwrap();
    let args = [
        ("created_since", second["created"].as_str().unwrap()),
        ("modified_since", second["modified"].as_str().unwrap()),
    ];
    for endpoint in ["urn:iki:ledger:items", "urn:iki:ledger:count"] {
        assert_eq!(json(&k, endpoint, &args)["total"], 1);
        let meta = ok(&k, Verb::Meta, endpoint, &[]);
        assert!(
            meta.contains("created_since")
                && meta.contains("modified_since")
                && meta.contains("dateTime"),
            "{meta}"
        );
    }
}

#[test]
fn timezone_is_required_for_both_boundaries() {
    use ikigai_core::{Error, Verb};
    let k = kernel();
    append(&k, "existing", &[]);
    for endpoint in ["urn:iki:ledger:items", "urn:iki:ledger:count"] {
        for name in ["created_since", "modified_since"] {
            let result = try_verb(&k, Verb::Source, endpoint, &[(name, "2026-11-01T18:30:00")]);
            assert!(
                matches!(result, Err(Error::InvalidArgument { name: n, detail }) if n == name && detail.contains("zone")),
                "{endpoint} {name}"
            );
        }
    }
}

#[test]
fn offset_boundary_matches_utc_boundary() {
    let k = kernel();
    append(&k, "existing", &[]);
    for endpoint in ["urn:iki:ledger:items", "urn:iki:ledger:count"] {
        for name in ["created_since", "modified_since"] {
            let utc = json(&k, endpoint, &[(name, "2026-09-15T00:00:00Z")]);
            let offset = json(&k, endpoint, &[(name, "2026-09-15T02:00:00+02:00")]);
            assert_eq!(utc["total"], 1);
            assert_eq!(offset["total"], utc["total"], "{endpoint} {name}");
            let later = json(&k, endpoint, &[(name, "2026-09-15T02:01:00+02:00")]);
            assert_eq!(later["total"], 0, "{endpoint} {name}");
        }
    }
}
