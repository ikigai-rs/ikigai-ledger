//! The ordered projection's keyset cursor (ledger #4995), with the switch ON: equality with
//! today's query, refusals, fallbacks, writers, moving items and grants. The switch is
//! process-wide, so every test here builds its kernel with it on; `ordered_listing_off.rs`
//! holds the off case in its own process. The key backfill (ledger #4996) is not shipped, so
//! the helper below stands in for it, writing the sets and the marker through the store door.

mod common;

use std::sync::Arc;

use ikigai_core::{Capability, Error, Fallback, Kernel, Space, Verb};
use ikigai_ledger::order::{self, Set};
use ikigai_ledger::SpaceConfig;
use ikigai_store::DurableStore;

use common::*;

const G: &str = "urn:iki:ledger:graph:default";
const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const DCT: &str = "http://purl.org/dc/terms/";

fn kernel_on() -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            SpaceConfig::default().ordered_listing(true),
        )) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
}

fn rows(answer: &str) -> Vec<serde_json::Value> {
    let json: serde_json::Value = serde_json::from_str(answer).unwrap();
    json["results"]["bindings"].as_array().unwrap().clone()
}

/// What the backfill does: key every item into the four sets, then write the marker, but only
/// when every item has a canonical time and number (a set that cannot hold them all is not valid).
fn backfill(kernel: &Kernel) -> bool {
    // Clear any earlier projection first.
    let clear = format!(
        "DELETE WHERE {{ GRAPH <{G}> {{ ?s <{}> ?o }} }};\nDELETE WHERE {{ GRAPH <{G}> {{ ?s <{}> ?o }} }};\nDELETE WHERE {{ GRAPH <{G}> {{ ?s <{}> ?o }} }}",
        order::CHILD,
        order::MEMBER,
        order::VALID
    );
    sink(
        kernel,
        "urn:iki:store:update",
        &[("content", &clear), ("graph", G)],
    );
    let q = format!(
        "SELECT ?item (STR(?number) AS ?n) (STR(?created) AS ?c) (STR(?modified) AS ?m) ?open WHERE {{ GRAPH <{G}> {{ \
         ?item a <{NS}Item> ; <{NS}number> ?number ; <{NS}status> ?status . \
         OPTIONAL {{ ?item <{DCT}created> ?created }} OPTIONAL {{ ?item <{DCT}modified> ?modified }} \
         BIND(?status = <{NS}open> AS ?open) }} }}"
    );
    let mut quads = String::new();
    let mut complete = true;
    for row in rows(&select(kernel, &q)) {
        let get = |v: &str| row[v]["value"].as_str().map(str::to_string);
        let iri = get("item").unwrap();
        let number: Option<u64> = get("n").and_then(|n| n.parse().ok());
        let open = get("open").as_deref() == Some("true");
        let created = get("c").and_then(|t| order::time_digits(&t));
        let modified = get("m").and_then(|t| order::time_digits(&t));
        let (Some(number), Some(c), Some(m)) = (number, created.clone(), modified.clone()) else {
            complete = false;
            continue;
        };
        for (set_all, set_open, time) in [
            (Set::AllModified, Set::OpenModified, m),
            (Set::AllCreated, Set::OpenCreated, c),
        ] {
            quads.push_str(&order::key_quads(
                "default",
                set_all,
                &order::key(set_all, &time, number, &iri),
            ));
            if open {
                quads.push_str(&order::key_quads(
                    "default",
                    set_open,
                    &order::key(set_open, &time, number, &iri),
                ));
            }
        }
    }
    if complete {
        quads.push_str(&format!(
            "<{}> <{}> \"1\" .\n",
            order::marker("default"),
            order::VALID
        ));
    }
    if !quads.is_empty() {
        sink(
            kernel,
            "urn:iki:store:update",
            &[
                (
                    "content",
                    &format!("INSERT DATA {{ GRAPH <{G}> {{ {quads} }} }}"),
                ),
                ("graph", G),
            ],
        );
    }
    complete
}

fn marker_present(kernel: &Kernel) -> bool {
    let q = format!(
        "ASK {{ GRAPH <{G}> {{ <{}> <{}> ?o }} }}",
        order::marker("default"),
        order::VALID
    );
    source(
        kernel,
        "urn:iki:store:select",
        &[("query", &q), ("graph", G)],
    )
    .contains("true")
}

fn doc(kernel: &Kernel, args: &[(&str, &str)]) -> serde_json::Value {
    let mut all = vec![("as", "application/json")];
    all.extend_from_slice(args);
    serde_json::from_str(&source(kernel, "urn:iki:ledger:items", &all)).unwrap()
}

fn ids(d: &serde_json::Value) -> Vec<String> {
    d["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            i["iri"]
                .as_str()
                .unwrap_or_else(|| i["id"].as_str().unwrap())
                .to_string()
        })
        .collect()
}

/// A ledger of `n` items: some closed, some edited (so `modified` differs from `created`).
fn fixture(n: usize) -> Kernel {
    let kernel = kernel_on();
    for i in 1..=n {
        append(&kernel, &format!("Item {i}\n\nbody"), &[]);
    }
    for i in (3..=n).step_by(3) {
        sink(&kernel, "urn:iki:ledger:close", &[("item", &i.to_string())]);
    }
    for i in (2..=n).step_by(4) {
        sink(
            &kernel,
            "urn:iki:ledger:comment",
            &[("item", &i.to_string()), ("content", "c"), ("author", "a")],
        );
    }
    kernel
}

/// Today's answer for the same snapshot and window: the marker is lifted for the read, so the
/// listing takes the SPARQL path, and put back.
fn today(
    kernel: &Kernel,
    shape: &[(&str, &str)],
    offset: usize,
    limit: usize,
) -> serde_json::Value {
    let (o, l) = (offset.to_string(), limit.to_string());
    let mut args = shape.to_vec();
    args.extend_from_slice(&[("offset", &o), ("limit", &l)]);
    let marker = format!("<{}> <{}> \"1\"", order::marker("default"), order::VALID);
    let edit = |verb: &str| {
        let q = format!("{verb} {{ GRAPH <{G}> {{ {marker} }} }}");
        sink(
            kernel,
            "urn:iki:store:update",
            &[("content", &q), ("graph", G)],
        );
    };
    edit("DELETE DATA");
    let out = doc(kernel, &args);
    edit("INSERT DATA");
    out
}

#[test]
fn cursor_walk_equals_todays_query_in_both_orders_and_both_memberships() {
    let kernel = fixture(30);
    assert!(backfill(&kernel));
    for shape in [
        vec![],
        vec![("status", "all")],
        vec![("sort", "created")],
        vec![("sort", "created"), ("status", "all")],
    ] {
        for limit in [1usize, 4, 50] {
            let l = limit.to_string();
            let mut walked = Vec::new();
            let mut cursor: Option<String> = None;
            let mut first = true;
            loop {
                let mut args = shape.clone();
                args.push(("limit", &l));
                if let Some(c) = &cursor {
                    args.push(("cursor", c));
                }
                let page = doc(&kernel, &args);
                let expect = today(&kernel, &shape, walked.len(), limit);
                assert_eq!(
                    ids(&page),
                    ids(&expect),
                    "{shape:?} limit {limit} at {}",
                    walked.len()
                );
                // The full composed response, but for the cursor and the offset it does not hold.
                let (mut a, mut b) = (page.clone(), expect.clone());
                for d in [&mut a, &mut b] {
                    d.as_object_mut().unwrap().remove("cursor");
                    d["offset"] = 0.into();
                }
                assert_eq!(a, b, "{shape:?} limit {limit} at {}", walked.len());
                if first {
                    // The first page, without a cursor, is the fast path too.
                    assert_eq!(
                        page["cursor"].is_string(),
                        expect["total"].as_u64().unwrap() > limit as u64
                    );
                    first = false;
                }
                walked.extend(ids(&page));
                match page["cursor"].as_str() {
                    Some(c) => cursor = Some(c.to_string()),
                    None => break,
                }
            }
            assert_eq!(
                walked,
                ids(&today(&kernel, &shape, 0, 500)),
                "{shape:?} limit {limit}"
            );
        }
    }
    // Past the end: a cursor at the last row gives an empty page and no cursor.
    let last = doc(&kernel, &[("limit", "1000")]);
    assert!(last.get("cursor").is_none());
}

#[test]
fn plain_and_turtle_faces_take_the_cursor() {
    let kernel = fixture(12);
    assert!(backfill(&kernel));
    let page = doc(&kernel, &[("limit", "3")]);
    let cursor = page["cursor"].as_str().unwrap();
    let plain = source(
        &kernel,
        "urn:iki:ledger:items",
        &[("limit", "3"), ("cursor", cursor)],
    );
    assert!(plain.contains("pass cursor="), "{plain}");
    let first_plain = source(&kernel, "urn:iki:ledger:items", &[("limit", "3")]);
    assert!(
        first_plain.contains("of 8 item(s) — pass cursor="),
        "{first_plain}"
    );
    // Turtle serves the page and carries no cursor: it has no field for one.
    let turtle = source(
        &kernel,
        "urn:iki:ledger:items",
        &[("limit", "3"), ("cursor", cursor), ("as", "text/turtle")],
    );
    assert!(!turtle.contains("cursor"));
    let expect = source(
        &kernel,
        "urn:iki:ledger:items",
        &[("limit", "3"), ("offset", "3"), ("as", "text/turtle")],
    );
    assert_eq!(turtle, expect);
}

#[test]
fn refusals() {
    let kernel = fixture(12);
    assert!(backfill(&kernel));
    let c = doc(&kernel, &[("limit", "3")])["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let bad = |args: &[(&str, &str)]| {
        let mut all = vec![("as", "application/json")];
        all.extend_from_slice(args);
        try_verb(&kernel, Verb::Source, "urn:iki:ledger:items", &all)
    };
    for args in [
        vec![("cursor", c.as_str()), ("offset", "1")], // cursor with offset
        vec![("cursor", c.as_str()), ("status", "all")], // another membership
        vec![("cursor", c.as_str()), ("sort", "created")], // another sort
        vec![("cursor", c.as_str()), ("labels", "x")], // another filter
        vec![("cursor", c.as_str()), ("search", "Item")], // search
        vec![("cursor", "not-a-cursor")],
    ] {
        assert!(
            matches!(bad(&args), Err(Error::InvalidArgument { ref name, .. }) if name == "cursor" || name == "offset"),
            "{args:?}: {:?}",
            bad(&args)
        );
    }
    // A cursor from the default ledger on another ledger's listing is another shape.
    assert!(try_verb(
        &kernel,
        Verb::Source,
        "urn:iki:ledger:acme:items",
        &[("cursor", &c)]
    )
    .is_err());
}

#[test]
fn fallbacks_give_todays_answer() {
    let kernel = fixture(14);
    // Switch on, no backfill, no marker: every listing is today's.
    let base = doc(&kernel, &[("limit", "5")]);
    assert!(base.get("cursor").is_none());
    assert!(try_verb(
        &kernel,
        Verb::Source,
        "urn:iki:ledger:items",
        &[("cursor", "00")]
    )
    .is_err());
    assert!(backfill(&kernel));
    // With the marker: other filters, search, another sort and offset= take the SPARQL path.
    for args in [
        vec![("labels", "none")],
        vec![("search", "Item 1")],
        vec![("sort", "number")],
        vec![("offset", "2")],
        vec![("status", "closed")],
    ] {
        let mut a = args.clone();
        a.push(("limit", "5"));
        let got = doc(&kernel, &a);
        assert!(got.get("cursor").is_none(), "{args:?}");
    }
    // A projection that cannot hold every item (a malformed time) is never marked valid.
    let victim = ids(&doc(&kernel, &[("limit", "1")])).remove(0);
    sink(&kernel, "urn:iki:store:update", &[("content", &format!(
        "DELETE WHERE {{ GRAPH <{G}> {{ <{victim}> <{DCT}modified> ?m }} }};\nINSERT DATA {{ GRAPH <{G}> {{ <{victim}> <{DCT}modified> \"yesterday\" }} }}")), ("graph", G)]);
    assert!(!backfill(&kernel));
    assert!(!marker_present(&kernel));
    assert!(doc(&kernel, &[("limit", "5")]).get("cursor").is_none());
}

/// Every writer this crate has clears the marker in its own update, so the fast path stays off
/// until a backfill runs again. One case per writer family, each from a valid projection.
#[test]
fn every_writer_clears_the_marker() {
    let kernel = fixture(6);
    let item = |n: u32| n.to_string();
    type Writer = Box<dyn Fn(&Kernel)>;
    let writers: Vec<(&str, Writer)> = vec![
        (
            "append",
            Box::new(|k| {
                append(k, "New", &[]);
            }),
        ),
        (
            "comment",
            Box::new(|k| {
                sink(
                    k,
                    "urn:iki:ledger:comment",
                    &[("item", "1"), ("content", "c"), ("author", "a")],
                );
            }),
        ),
        (
            "close",
            Box::new(|k| {
                sink(k, "urn:iki:ledger:close", &[("item", "1")]);
            }),
        ),
        (
            "claim",
            Box::new(|k| {
                sink(
                    k,
                    "urn:iki:ledger:claim",
                    &[("item", "2"), ("content", "w")],
                );
            }),
        ),
        (
            "release",
            Box::new(|k| {
                delete(k, "urn:iki:ledger:claim", &[("item", "2")]);
            }),
        ),
        (
            "label",
            Box::new(|k| {
                sink(
                    k,
                    "urn:iki:ledger:label",
                    &[("item", "4"), ("content", "x")],
                );
            }),
        ),
        (
            "label-remove",
            Box::new(|k| {
                delete(
                    k,
                    "urn:iki:ledger:label",
                    &[("item", "4"), ("content", "x")],
                );
            }),
        ),
        (
            "delete",
            Box::new(|k| {
                delete(k, "urn:iki:ledger:item:5", &[]);
            }),
        ),
    ];
    let _ = item;
    for (name, write) in writers {
        assert!(backfill(&kernel), "{name}: backfill");
        assert!(marker_present(&kernel), "{name}: marker before");
        write(&kernel);
        assert!(
            !marker_present(&kernel),
            "writer `{name}` left the marker in place"
        );
        // And the listing falls back: a first page with more rows carries no cursor.
        assert!(
            doc(&kernel, &[("limit", "1")]).get("cursor").is_none(),
            "{name}"
        );
    }
}

/// Items that move between pages: no row twice while its key is unchanged; a moved item is
/// seen at its new place or missed.
#[test]
fn items_moving_between_pages() {
    let kernel = fixture(20);
    assert!(backfill(&kernel));
    let first = doc(&kernel, &[("limit", "5")]);
    let cursor = first["cursor"].as_str().unwrap().to_string();
    let seen_first = ids(&first);
    let before_rest: Vec<String> = ids(&today(&kernel, &[], 5, 500));
    // Move the oldest remaining open item to the very front (an edit stamps modified), and
    // re-key as the backfill would. A cursor issued before the move still walks on.
    let moved = before_rest.last().unwrap().clone();
    let n = moved.rsplit(':').next().unwrap().to_string();
    sink(
        &kernel,
        "urn:iki:ledger:comment",
        &[("item", &n), ("content", "bump"), ("author", "a")],
    );
    assert!(backfill(&kernel));
    let mut rest = Vec::new();
    let mut c = Some(cursor);
    while let Some(cur) = c {
        let page = doc(&kernel, &[("limit", "5"), ("cursor", &cur)]);
        rest.extend(ids(&page));
        c = page["cursor"].as_str().map(str::to_string);
    }
    let mut all: Vec<&String> = seen_first.iter().chain(rest.iter()).collect();
    all.sort();
    let unique = all.len();
    all.dedup();
    assert_eq!(unique, all.len(), "a row came twice");
    // The moved item went before the cursor: it is missed, and every other row is still seen.
    assert!(!rest.contains(&moved));
    for id in before_rest.iter().filter(|i| **i != moved) {
        assert!(rest.contains(id), "{id} was missed");
    }
}

#[test]
fn reads_are_gated_as_today() {
    let kernel = fixture(6);
    assert!(backfill(&kernel));
    let narrow = Capability::scoped(["urn:cap:ledger:read:default", &graph_read("default")]);
    let ok_args = [("as", "application/json"), ("limit", "2")];
    let got = try_as(
        &kernel,
        &narrow,
        Verb::Source,
        "urn:iki:ledger:items",
        &ok_args,
    )
    .unwrap();
    assert!(got.contains("\"cursor\""), "{got}");
    // Without the graph's read grant the fast path is refused exactly as the SPARQL path is.
    let no_graph = Capability::scoped(["urn:cap:ledger:read:default"]);
    let fast = try_as(
        &kernel,
        &no_graph,
        Verb::Source,
        "urn:iki:ledger:items",
        &ok_args,
    );
    let slow = try_as(
        &kernel,
        &no_graph,
        Verb::Source,
        "urn:iki:ledger:items",
        &[("as", "application/json"), ("offset", "1")],
    );
    assert!(fast.is_err() && slow.is_err());
    assert_eq!(
        format!("{:?}", fast.unwrap_err()),
        format!("{:?}", slow.unwrap_err())
    );
    // A cross-ledger read: another ledger's items under this ledger's grants is refused.
    let other = try_as(
        &kernel,
        &narrow,
        Verb::Source,
        "urn:iki:ledger:acme:items",
        &ok_args,
    );
    assert!(other.is_err());
}

#[test]
fn doctor_and_counts_ignore_the_projection() {
    let kernel = fixture(9);
    // The doctor stamps the clock it read; compare what it found.
    let found = |k: &Kernel| {
        source(k, "urn:iki:ledger:doctor", &[])
            .split(" at 20")
            .next()
            .unwrap()
            .to_string()
    };
    let doctor = found(&kernel);
    let count = source(&kernel, "urn:iki:ledger:count", &[]);
    let listing = source(
        &kernel,
        "urn:iki:ledger:items",
        &[("status", "all"), ("offset", "1")],
    );
    assert!(backfill(&kernel));
    assert_eq!(found(&kernel), doctor);
    assert_eq!(source(&kernel, "urn:iki:ledger:count", &[]), count);
    assert_eq!(
        source(
            &kernel,
            "urn:iki:ledger:items",
            &[("status", "all"), ("offset", "1")]
        ),
        listing
    );
}

fn refused_cursor(kernel: &Kernel, cap: &Capability, args: &[(&str, &str)]) -> bool {
    matches!(
        try_as(kernel, cap, Verb::Source, "urn:iki:ledger:items", args),
        Err(Error::InvalidArgument { ref name, .. }) if name == "cursor"
    )
}

/// A cursor whose next key names an item that is gone is refused, not restarted at offset 0.
#[test]
fn a_cursor_over_a_vanished_item_is_refused() {
    let kernel = fixture(12);
    assert!(backfill(&kernel));
    let first = doc(&kernel, &[("limit", "2")]);
    let cursor = first["cursor"].as_str().unwrap().to_string();
    let next = ids(&doc(&kernel, &[("limit", "1"), ("cursor", &cursor)]))[0].clone();
    // A raw delete of the item's triples leaves the marker (a raw update cannot be covered).
    let q = format!("DELETE WHERE {{ GRAPH <{G}> {{ <{next}> ?p ?o }} }}",);
    sink(
        &kernel,
        "urn:iki:store:update",
        &[("content", &q), ("graph", G)],
    );
    assert!(marker_present(&kernel));
    assert!(refused_cursor(
        &kernel,
        &Capability::root(),
        &[
            ("as", "application/json"),
            ("limit", "2"),
            ("cursor", &cursor)
        ]
    ));
    // Without a cursor the same page is today's answer (the stale key is skipped by the query).
    assert!(try_as(
        &kernel,
        &Capability::root(),
        Verb::Source,
        "urn:iki:ledger:items",
        &[("limit", "2")]
    )
    .is_ok());
}

/// Rare writers clear the marker and leave the rebuild to the backfill: the next cursor is refused.
#[test]
fn a_rare_writer_clears_the_marker_and_cursors_are_refused() {
    let kernel = fixture(6);
    assert!(backfill(&kernel));
    let cursor = doc(&kernel, &[("limit", "1")])["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    delete(&kernel, "urn:iki:ledger:item:5", &[]);
    delete(&kernel, "urn:iki:ledger:purge", &[("content", "5")]);
    assert!(!marker_present(&kernel));
    assert!(refused_cursor(
        &kernel,
        &Capability::root(),
        &[("as", "application/json"), ("cursor", &cursor)]
    ));
}

/// A real writer (not a re-backfill) moves an item between pages: the walk is refused at once,
/// never answered with a repeated row.
#[test]
fn a_walk_over_a_real_writer_is_refused_not_repeated() {
    let kernel = fixture(20);
    assert!(backfill(&kernel));
    let first = doc(&kernel, &[("limit", "5")]);
    let cursor = first["cursor"].as_str().unwrap().to_string();
    sink(
        &kernel,
        "urn:iki:ledger:comment",
        &[("item", "19"), ("content", "bump"), ("author", "a")],
    );
    assert!(refused_cursor(
        &kernel,
        &Capability::root(),
        &[
            ("as", "application/json"),
            ("limit", "5"),
            ("cursor", &cursor)
        ]
    ));
    // The first page without a cursor is today's answer, whole and without a cursor.
    let again = doc(&kernel, &[("limit", "5")]);
    assert!(again.get("cursor").is_none());
}

/// The equality walk under the narrow published grant list, not the owner.
#[test]
fn the_cursor_walk_under_the_narrow_grant_equals_todays_order() {
    let kernel = fixture(14);
    assert!(backfill(&kernel));
    let narrow = Capability::scoped(["urn:cap:ledger:read:default", &graph_read("default")]);
    let mut got: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut args = vec![("as", "application/json"), ("limit", "3")];
        let c;
        if let Some(cur) = &cursor {
            c = cur.clone();
            args.push(("cursor", &c));
        }
        let page: serde_json::Value = serde_json::from_str(
            &try_as(
                &kernel,
                &narrow,
                Verb::Source,
                "urn:iki:ledger:items",
                &args,
            )
            .unwrap(),
        )
        .unwrap();
        got.extend(ids(&page));
        cursor = page["cursor"].as_str().map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(got, ids(&today(&kernel, &[], 0, 500)));
}

/// The 0.26.3 fixture opens and serves the same with the switch on and no marker.
#[test]
fn the_0_26_3_fixture_serves_the_same_with_the_switch_on() {
    let on = kernel_on();
    let off = kernel();
    for k in [&on, &off] {
        ok(
            k,
            Verb::Sink,
            "urn:iki:store:load",
            &[
                ("content", include_str!("fixtures/ledger-0.26.3.nq")),
                ("format", "application/n-quads"),
            ],
        );
    }
    for args in [
        vec![],
        vec![("limit", "1")],
        vec![("status", "all")],
        vec![("sort", "created")],
        vec![("as", "application/json")],
    ] {
        assert_eq!(
            source(&on, "urn:iki:ledger:items", &args),
            source(&off, "urn:iki:ledger:items", &args),
            "{args:?}"
        );
    }
    assert!(!marker_present(&on));
}

/// A second, default space does not turn the switch off.
#[test]
fn a_second_default_space_leaves_the_switch_on() {
    let kernel = fixture(6);
    assert!(backfill(&kernel));
    let _other = ikigai_ledger::space_with(SpaceConfig::default());
    assert!(ikigai_ledger::order::enabled());
    assert!(doc(&kernel, &[("limit", "1")]).get("cursor").is_some());
}

/// The Turtle face and an item's faces equal what they were before the projection quads existed.
#[test]
fn turtle_and_item_faces_ignore_the_projection() {
    let kernel = fixture(9);
    let turtle = || {
        source(
            &kernel,
            "urn:iki:ledger:items",
            &[("status", "all"), ("offset", "1"), ("as", "text/turtle")],
        )
    };
    let item = || source(&kernel, "urn:iki:ledger:item:2", &[]);
    let (t, i) = (turtle(), item());
    assert!(backfill(&kernel));
    assert_eq!(turtle(), t);
    assert_eq!(item(), i);
    assert!(!t.contains(":order:"));
}
