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
    kernel_on_with(DurableStore::in_memory().unwrap())
}

fn kernel_on_with(store: DurableStore) -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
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
        "DELETE WHERE {{ GRAPH <{G}> {{ ?s <{}> ?o }} }};\nDELETE WHERE {{ GRAPH <{G}> {{ ?s <{}> ?o }} }};\nDELETE WHERE {{ GRAPH <{G}> {{ ?s <{}> ?o }} }};\nDELETE WHERE {{ GRAPH <{G}> {{ ?s <{}> ?o }} }}",
        order::CHILD,
        order::MEMBER,
        order::VALID,
        order::ORDER_AT
    );
    sink(
        kernel,
        "urn:iki:store:update",
        &[("content", &clear), ("graph", G)],
    );
    // Every value of every key field, one row each: an item with two values of one is keyed
    // nowhere (all four sets or none, as the writers' maintenance does).
    let q = format!(
        "SELECT ?item ?p ?o WHERE {{ GRAPH <{G}> {{ ?item a <{NS}Item> ; ?p ?o . \
         VALUES ?p {{ <{NS}number> <{NS}status> <{DCT}created> <{DCT}modified> }} }} }}"
    );
    let mut fields: std::collections::BTreeMap<String, Vec<(String, serde_json::Value)>> =
        Default::default();
    for row in rows(&select(kernel, &q)) {
        fields
            .entry(row["item"]["value"].as_str().unwrap().to_string())
            .or_default()
            .push((
                row["p"]["value"].as_str().unwrap().to_string(),
                row["o"].clone(),
            ));
    }
    let mut quads = String::new();
    let mut complete = true;
    for (iri, values) in fields {
        let one = |p: &str| -> Option<serde_json::Value> {
            let mut matching = values.iter().filter(|(q, _)| q == p);
            let first = matching.next()?.1.clone();
            matching.next().is_none().then_some(first)
        };
        let literal = |o: &serde_json::Value| -> Option<String> {
            (o["type"] == "literal" || o["type"] == "typed-literal")
                .then(|| o["value"].as_str().map(str::to_string))
                .flatten()
        };
        // The listing's canonical rules: an `xsd:integer` number, canonical times.
        let number = one(&format!("{NS}number"))
            .filter(|o| o["datatype"] == "http://www.w3.org/2001/XMLSchema#integer")
            .and_then(|o| literal(&o))
            .and_then(|n| order::number(&n));
        let status = one(&format!("{NS}status"));
        let open = status.as_ref().and_then(|s| s["value"].as_str()) == Some(&format!("{NS}open"));
        let created = one(&format!("{DCT}created"))
            .and_then(|o| literal(&o))
            .and_then(|t| order::time_digits(&t));
        let modified = one(&format!("{DCT}modified"))
            .and_then(|o| literal(&o))
            .and_then(|t| order::time_digits(&t));
        let (Some(number), Some(_), Some(c), Some(m)) = (number, status, created, modified) else {
            complete = false;
            continue;
        };
        let id = iri.rsplit(':').next().unwrap();
        let subject = order::item_subject("default", id);
        for (set_all, set_open, time) in [
            (Set::AllModified, Set::OpenModified, m),
            (Set::AllCreated, Set::OpenCreated, c),
        ] {
            let mut sets = vec![set_all];
            if open {
                sets.push(set_open);
            }
            for set in sets {
                let key = order::key(set, &time, number, &iri).unwrap();
                quads.push_str(&order::key_quads("default", set, &key));
                quads.push_str(&format!(
                    "<{subject}> <{}> \"{} {}\" .\n",
                    order::ORDER_AT,
                    order::node("default", set, &key[..order::LEAF]),
                    &key[order::LEAF..]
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
    // In chunks under the store's text bound, the marker (the last line) in the last.
    let mut chunk = String::new();
    let lines: Vec<&str> = quads.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        chunk.push_str(line);
        chunk.push('\n');
        if chunk.len() > 900_000 || i + 1 == lines.len() {
            sink(
                kernel,
                "urn:iki:store:update",
                &[
                    (
                        "content",
                        &format!("INSERT DATA {{ GRAPH <{G}> {{ {chunk} }} }}"),
                    ),
                    ("graph", G),
                ],
            );
            chunk.clear();
        }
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

/// A write that clears the marker (here an `about` Sink too large to maintain; a purge no longer
/// clears it, rework 6 point 4) makes the next cursor refused rather than answered from a set
/// nobody kept. Delete is maintained.
#[test]
fn a_write_that_clears_the_marker_makes_cursors_refused() {
    let kernel = fixture(6);
    assert!(backfill(&kernel));
    let cursor = doc(&kernel, &[("limit", "1")])["cursor"]
        .as_str()
        .unwrap()
        .to_string();
    delete(&kernel, "urn:iki:ledger:item:5", &[]);
    assert!(marker_present(&kernel), "delete is maintained");
    let targets: Vec<String> = (0..ABOUT_TARGETS)
        .map(|i| format!("urn:test:about:{i}"))
        .collect();
    sink(
        &kernel,
        "urn:iki:ledger:item:1:about",
        &[("content", &targets.join(" "))],
    );
    assert!(!marker_present(&kernel), "the about Sink clears");
    assert!(refused_cursor(
        &kernel,
        &Capability::root(),
        &[("as", "application/json"), ("cursor", &cursor)]
    ));
}
/// A walk where an item moves from BEHIND the cursor to AHEAD of it: it is seen once, at its
/// new place, and no other row is repeated or skipped.
#[test]
fn an_item_moved_ahead_of_the_cursor_is_seen_once_at_its_new_place() {
    let kernel = fixture(20);
    assert!(backfill(&kernel));
    // created order, open: append moves nothing, but a close moves an item OUT, and a reopen
    // moves it back IN at its old created key. Close an item on page one, take the cursor,
    // then reopen it while a later page is unread: it stays before the cursor, missed by the
    // rest of the walk. Instead, close a later item and reopen it: seen once at its place.
    let args = [("sort", "created"), ("limit", "4")];
    let first = doc(&kernel, &args);
    let mut seen = ids(&first);
    let cursor = first["cursor"].as_str().unwrap().to_string();
    let rest_before = ids(&today(&kernel, &[("sort", "created")], 4, 500));
    let mover = rest_before[2].clone();
    let n = mover.rsplit(':').next().unwrap().to_string();
    sink(&kernel, "urn:iki:ledger:close", &[("item", &n)]);
    sink(&kernel, "urn:iki:ledger:reopen", &[("item", &n)]);
    assert!(marker_present(&kernel));
    let mut c = Some(cursor);
    while let Some(cur) = c {
        let page = doc(
            &kernel,
            &[("sort", "created"), ("limit", "4"), ("cursor", &cur)],
        );
        seen.extend(ids(&page));
        c = page["cursor"].as_str().map(str::to_string);
    }
    assert_eq!(seen.iter().filter(|i| **i == mover).count(), 1);
    assert_eq!(seen, ids(&today(&kernel, &[("sort", "created")], 0, 500)));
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
    // Compared against expected text, not a second kernel: the switch is process-wide and
    // `kernel_on()` sets it, so a `kernel()` here would run with it on too (rework 6 point 5).
    // `ordered_listing_off.rs` checks the same file with the switch off.
    let on = kernel_on();
    ok(
        &on,
        Verb::Sink,
        "urn:iki:store:load",
        &[
            ("content", include_str!("fixtures/ledger-0.26.3.nq")),
            ("format", "application/n-quads"),
        ],
    );
    let mut got = String::new();
    for args in [
        vec![],
        vec![("limit", "1")],
        vec![("status", "all")],
        vec![("sort", "created")],
        vec![("as", "application/json")],
    ] {
        got.push_str(&format!("## {args:?}\n"));
        got.push_str(&source(&on, "urn:iki:ledger:items", &args));
        got.push('\n');
    }
    assert_eq!(got, include_str!("fixtures/ledger-0.26.3.items.txt"));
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

/// Every quad under the ledger's `order:` names but the marker, sorted: the projection.
fn projection(kernel: &Kernel) -> Vec<String> {
    let q = format!(
        "SELECT ?s ?p ?o WHERE {{ GRAPH <{G}> {{ ?s ?p ?o \
         FILTER(STRSTARTS(STR(?s), \"urn:iki:ledger:default:order:\") && ?p != <{}>) }} }}",
        order::VALID
    );
    let mut out: Vec<String> = rows(&select(kernel, &q))
        .iter()
        .map(|r| {
            format!(
                "{} {} {}",
                r["s"]["value"].as_str().unwrap(),
                r["p"]["value"].as_str().unwrap(),
                r["o"]["value"].as_str().unwrap()
            )
        })
        .collect();
    out.sort();
    out
}

/// After `write`, the projection equals a fresh backfill of the same ledger, quad for quad, and
/// the marker stayed: the writer maintained the sets in its own update.
fn maintained(kernel: &Kernel, name: &str, write: impl Fn(&Kernel)) {
    assert!(backfill(kernel), "{name}: backfill");
    write(kernel);
    assert!(
        marker_present(kernel),
        "{name}: the writer cleared the marker"
    );
    let after = projection(kernel);
    assert!(backfill(kernel), "{name}: re-backfill");
    let fresh = projection(kernel);
    assert_eq!(
        after, fresh,
        "{name}: the projection differs from a backfill"
    );
    // And the walk equals today's query in all four sets.
    for shape in [
        vec![],
        vec![("status", "all")],
        vec![("sort", "created")],
        vec![("status", "all"), ("sort", "created")],
    ] {
        let mut walked = Vec::new();
        let mut args = shape.clone();
        args.push(("limit", "3"));
        let mut page = doc(kernel, &args);
        loop {
            walked.extend(ids(&page));
            let Some(c) = page["cursor"].as_str().map(str::to_string) else {
                break;
            };
            let mut a = args.clone();
            a.push(("cursor", &c));
            page = doc(kernel, &a);
        }
        assert_eq!(
            walked,
            ids(&today(kernel, &shape, 0, 500)),
            "{name}: {shape:?}"
        );
    }
}

#[test]
fn append_maintains_the_sets() {
    maintained(&fixture(6), "append", |k| {
        append(k, "New", &[]);
    });
}

#[test]
fn edit_maintains_the_sets() {
    maintained(&fixture(6), "edit", |k| {
        sink(k, "urn:iki:ledger:item:2", &[("content", "Retitled")]);
    });
}

#[test]
fn comment_maintains_the_sets() {
    maintained(&fixture(6), "comment", |k| {
        sink(
            k,
            "urn:iki:ledger:comment",
            &[("item", "1"), ("content", "c"), ("author", "a")],
        );
    });
}

#[test]
fn close_and_reopen_maintain_the_sets() {
    let kernel = fixture(6);
    maintained(&kernel, "close", |k| {
        sink(k, "urn:iki:ledger:close", &[("item", "1")]);
    });
    maintained(&kernel, "reopen", |k| {
        sink(k, "urn:iki:ledger:reopen", &[("item", "1")]);
    });
}

#[test]
fn claim_and_release_maintain_the_sets() {
    let kernel = fixture(6);
    maintained(&kernel, "claim", |k| {
        sink(
            k,
            "urn:iki:ledger:claim",
            &[("item", "2"), ("content", "w")],
        );
    });
    maintained(&kernel, "release", |k| {
        delete(k, "urn:iki:ledger:claim", &[("item", "2")]);
    });
}

#[test]
fn lapse_maintains_the_sets() {
    let kernel = fixture(6);
    sink(
        &kernel,
        "urn:iki:ledger:claim",
        &[("item", "2"), ("content", "w"), ("lease", "PT1S")],
    );
    // The ticking clock moves a second per reading: the lease has run out by now.
    for _ in 0..3 {
        let _ = source(&kernel, "urn:iki:ledger:item:2", &[]);
    }
    maintained(&kernel, "lapse", |k| {
        let out = sink(k, "urn:iki:ledger:lapse", &[]);
        assert!(out.contains("recorded 1"), "{out}");
    });
}

#[test]
fn label_add_and_remove_maintain_the_sets() {
    let kernel = fixture(6);
    maintained(&kernel, "label", |k| {
        sink(
            k,
            "urn:iki:ledger:label",
            &[("item", "4"), ("content", "x")],
        );
    });
    maintained(&kernel, "label-remove", |k| {
        delete(
            k,
            "urn:iki:ledger:label",
            &[("item", "4"), ("content", "x")],
        );
    });
}

#[test]
fn defer_and_resume_maintain_the_sets() {
    let kernel = fixture(6);
    maintained(&kernel, "defer", |k| {
        sink(k, "urn:iki:ledger:defer", &[("item", "3")]);
    });
    maintained(&kernel, "resume", |k| {
        delete(k, "urn:iki:ledger:defer", &[("item", "3")]);
    });
}

#[test]
fn delete_maintains_the_sets() {
    maintained(&fixture(6), "delete", |k| {
        delete(k, "urn:iki:ledger:item:5", &[]);
    });
}

/// Two writers on one item at once leave the sets equal to a backfill.
#[test]
fn concurrent_writers_on_one_item_all_land_and_leave_the_sets_consistent() {
    let kernel = Arc::new(fixture(6));
    assert!(backfill(&kernel));
    std::thread::scope(|scope| {
        for i in 0..4 {
            let k = Arc::clone(&kernel);
            scope.spawn(move || {
                let body = format!("c{i}");
                let _ = try_verb(
                    &k,
                    Verb::Sink,
                    "urn:iki:ledger:comment",
                    &[("item", "1"), ("content", &body), ("author", "a")],
                );
                let _ = try_verb(
                    &k,
                    Verb::Sink,
                    if i % 2 == 0 {
                        "urn:iki:ledger:close"
                    } else {
                        "urn:iki:ledger:reopen"
                    },
                    &[("item", "1")],
                );
            });
        }
    });
    // Every comment landed, whichever path its maintenance took.
    let landed = source(&kernel, "urn:iki:ledger:item:1", &[("as", "text/plain")]);
    for i in 0..4 {
        assert!(landed.contains(&format!("c{i}")), "comment c{i} landed");
    }
    // Rework 4: each writer reads the item's place before its update and guards on it. A
    // writer whose read another writer overtook clears the marker (the slow, correct path);
    // otherwise the sets equal a fresh backfill.
    // With the marker gone the sets may be stale, but never torn.
    consistent(&kernel);
    if marker_present(&kernel) {
        let after = projection(&kernel);
        assert!(backfill(&kernel));
        assert_eq!(after, projection(&kernel));
    }
}

/// Empty leaves and edges (left by an older writer, or by hand) do not change a walk.
#[test]
fn a_walk_over_empty_leaves_is_correct() {
    let kernel = fixture(9);
    assert!(backfill(&kernel));
    let mut quads = String::new();
    for set in [
        Set::AllModified,
        Set::OpenModified,
        Set::AllCreated,
        Set::OpenCreated,
    ] {
        for key in ["000000000000", "500000000000", "999999999999"] {
            // Edges down to a leaf with no member.
            let full = format!("{key}000000000000000000|urn:none");
            let edges: String = order::key_quads("default", set, &full)
                .lines()
                .filter(|l| !l.contains(order::MEMBER))
                .map(|l| format!("{l}\n"))
                .collect();
            quads.push_str(&edges);
        }
    }
    sink(
        &kernel,
        "urn:iki:store:update",
        &[
            (
                "content",
                &format!("INSERT DATA {{ GRAPH <{G}> {{ {quads} }} }}"),
            ),
            ("graph", G),
        ],
    );
    for shape in [vec![], vec![("status", "all")], vec![("sort", "created")]] {
        let mut walked = Vec::new();
        let mut args = shape.clone();
        args.push(("limit", "2"));
        let mut page = doc(&kernel, &args);
        loop {
            walked.extend(ids(&page));
            let Some(c) = page["cursor"].as_str().map(str::to_string) else {
                break;
            };
            let mut a = args.clone();
            a.push(("cursor", &c));
            page = doc(&kernel, &a);
        }
        assert_eq!(walked, ids(&today(&kernel, &shape, 0, 500)), "{shape:?}");
    }
}

/// A real writer (no re-backfill) moves an item from behind the cursor to the front: the walk
/// is ANSWERED, not refused, and no row is repeated or skipped; the moved item was seen once.
#[test]
fn a_walk_over_a_real_writer_is_answered() {
    let kernel = fixture(20);
    assert!(backfill(&kernel));
    let first = doc(&kernel, &[("limit", "5")]);
    let mut seen = ids(&first);
    let cursor = first["cursor"].as_str().unwrap().to_string();
    // Bump an item on page one: it moves to the very front, before the cursor.
    let n = seen[3].rsplit(':').next().unwrap().to_string();
    sink(
        &kernel,
        "urn:iki:ledger:comment",
        &[("item", &n), ("content", "bump"), ("author", "a")],
    );
    assert!(marker_present(&kernel));
    let mut c = Some(cursor);
    while let Some(cur) = c {
        let page = doc(&kernel, &[("limit", "5"), ("cursor", &cur)]);
        seen.extend(ids(&page));
        c = page["cursor"].as_str().map(str::to_string);
    }
    let mut sorted = seen.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), seen.len(), "a row came twice");
    let mut now = ids(&today(&kernel, &[], 0, 500));
    now.sort();
    assert_eq!(sorted, now, "a row was skipped");
}

/// Rework 4, point 2: a write must not copy the whole projection through the store's scoped
/// door. The door copies only quads matching an update's constants and refuses past
/// `max_scoped_copy_quads`; a ledger whose projection is larger than that bound must still
/// take a comment, and the sets must still equal a fresh backfill after it.
#[test]
fn a_write_copies_only_its_items_place_not_the_projection() {
    const BOUND: usize = 200;
    let kernel = kernel_on_with(
        DurableStore::in_memory()
            .unwrap()
            .with_max_scoped_copy_quads(BOUND),
    );
    // 40 items, each with a member and an `orderAt` in each of its four sets: past the bound.
    for i in 1..=40 {
        append(&kernel, &format!("Item {i}\n\nbody"), &[]);
    }
    assert!(backfill(&kernel));
    assert!(
        projection(&kernel).len() > BOUND,
        "the fixture must hold more projection quads than the bound"
    );
    maintained(&kernel, "comment under a small copy bound", |k| {
        sink(
            k,
            "urn:iki:ledger:comment",
            &[("item", "5"), ("content", "c"), ("author", "a")],
        );
    });
}

/// Every `orderAt` has its member, and every member has the `orderAt` that names it: the
/// sets may be stale (the marker says so), never torn.
fn consistent(kernel: &Kernel) {
    let quads = projection(kernel);
    let at = format!(" {} ", order::ORDER_AT);
    let member = format!(" {} ", order::MEMBER);
    let ats: Vec<String> = quads
        .iter()
        .filter_map(|q| q.split_once(at.as_str()).map(|(_, o)| o.to_string()))
        .collect();
    let members: Vec<String> = quads
        .iter()
        .filter_map(|q| {
            q.split_once(member.as_str())
                .map(|(leaf, rest)| format!("{leaf} {rest}"))
        })
        .collect();
    for a in &ats {
        assert!(members.contains(a), "orderAt {a} has no member");
    }
    for m in &members {
        assert!(ats.contains(m), "member {m} has no orderAt");
    }
}

/// Rework 5, point 3d: the guard through a real writer. A hook between the comment's place
/// read and its update lands a second comment on the same item, which moves it. The first
/// comment's guard sees the moved place: it maintains nothing and clears the marker; both
/// comments land; the sets are left consistent.
#[test]
fn a_place_changed_between_the_read_and_the_write_clears_the_marker() {
    let kernel = Arc::new(fixture(6));
    assert!(backfill(&kernel));
    let k = Arc::clone(&kernel);
    order::test_hooks::between_read_and_update("first-of-two-racing-comments", move || {
        std::thread::spawn(move || {
            sink(
                &k,
                "urn:iki:ledger:comment",
                &[
                    ("item", "5"),
                    ("content", "second, in between"),
                    ("author", "a"),
                ],
            );
        })
        .join()
        .unwrap();
    });
    sink(
        &kernel,
        "urn:iki:ledger:comment",
        &[
            ("item", "5"),
            ("content", "first-of-two-racing-comments"),
            ("author", "a"),
        ],
    );
    assert!(!marker_present(&kernel), "the guard must clear the marker");
    let landed = source(&kernel, "urn:iki:ledger:item:5", &[("as", "text/plain")]);
    assert!(landed.contains("first-of-two-racing-comments"), "{landed}");
    assert!(landed.contains("second, in between"), "{landed}");
    consistent(&kernel);
}

/// A clock that advances one millisecond per reading, from a minute boundary: many items land
/// in one minute leaf.
struct MilliClock(std::sync::atomic::AtomicU64);

impl ikigai_core::Clock for MilliClock {
    fn now(&self) -> ikigai_core::Time {
        ikigai_core::Time::from_millis(self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst))
    }
}

/// A kernel with the switch on over a store whose scoped door copies at most `bound` quads,
/// and its clock, which a test may move.
fn bounded_kernel(bound: usize) -> (Kernel, Arc<MilliClock>) {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(
            DurableStore::in_memory()
                .unwrap()
                .with_max_scoped_copy_quads(bound),
        )) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            SpaceConfig::default().ordered_listing(true),
        )) as Arc<dyn Space>,
    ]);
    let clock = Arc::new(MilliClock(std::sync::atomic::AtomicU64::new(
        1_789_430_400_000,
    )));
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(clock.clone());
    (kernel, clock)
}

/// Round 8, point 3 (was `a_full_minute_leaf_is_still_copied_whole_by_a_write`, which pinned
/// rework 5 point 3a): a write that does not change an item's status leaves its two created
/// sets alone, so it no longer copies the item's created minute leaves. 60 items created in one
/// minute hold 120 quads in each created leaf; once each was modified in a minute of its own, a
/// comment on one lands under a copy bound of 200, the marker stays and the sets equal a
/// backfill. Before round 8 the same comment was refused.
#[test]
fn a_comment_leaves_a_full_created_minute_alone() {
    const BOUND: usize = 200;
    let (kernel, clock) = bounded_kernel(BOUND);
    for i in 1..=60 {
        append(&kernel, &format!("Item {i}\n\nbody"), &[]);
    }
    for i in 1..=60 {
        clock
            .0
            .fetch_add(60_000, std::sync::atomic::Ordering::SeqCst);
        sink(
            &kernel,
            "urn:iki:ledger:comment",
            &[("item", &i.to_string()), ("content", "c"), ("author", "a")],
        );
    }
    clock
        .0
        .fetch_add(60_000, std::sync::atomic::Ordering::SeqCst);
    maintained(
        &kernel,
        "a comment on an item of a full created minute",
        |k| {
            sink(
                k,
                "urn:iki:ledger:comment",
                &[("item", "30"), ("content", "c"), ("author", "a")],
            );
        },
    );
}

/// Round 8, point 3, the part left as it is: a minute in which very many items were MODIFIED
/// is still copied whole by a write on one of them, since the write moves the item out of that
/// minute and the prune reads whether the leaf empties. 120 items created (and so modified) in
/// one minute: a comment on one is refused under a copy bound of 200 (60 now land: only the two
/// modified leaves are copied, no longer the created ones too). Splitting the leaf is
/// postponed on purpose; this test flips when it is done.
#[test]
fn a_full_modified_minute_leaf_is_still_copied_whole_by_a_write() {
    const BOUND: usize = 200;
    const MANY: usize = 120;
    let (kernel, _clock) = bounded_kernel(BOUND);
    for i in 1..=MANY {
        append(&kernel, &format!("Item {i}\n\nbody"), &[]);
    }
    assert!(backfill(&kernel));
    let refused = try_verb(
        &kernel,
        Verb::Sink,
        "urn:iki:ledger:comment",
        &[("item", "30"), ("content", "c"), ("author", "a")],
    );
    let message = format!("{refused:?}");
    assert!(
        refused.is_err() && message.contains("copy"),
        "{message}: the write no longer copies the whole modified leaf"
    );
}

/// Round 8, point 3: a write that changes the status (a close) still moves the item between
/// the open and the all sets, created ones included; a write that does not (a comment) leaves
/// the created members where they were; both keep the marker and equal a backfill.
#[test]
fn a_close_moves_the_created_sets_and_a_comment_does_not() {
    let kernel = fixture(6);
    maintained(&kernel, "close", |k| {
        sink(
            k,
            "urn:iki:ledger:close",
            &[("item", "3"), ("reason", "done")],
        );
    });
    let created = |k: &Kernel| -> Vec<String> {
        projection(k)
            .into_iter()
            .filter(|q| q.contains(":order:item:") && q.contains("-created:"))
            .collect()
    };
    let before = created(&kernel);
    maintained(&kernel, "comment", |k| {
        sink(
            k,
            "urn:iki:ledger:comment",
            &[("item", "2"), ("content", "c"), ("author", "a")],
        );
    });
    assert_eq!(created(&kernel), before, "the created places did not move");
}

/// Round 8, point 3, the safety net: a light write over an item whose status changed
/// changes it anyway (here a raw store update behind the ledger's back, then a comment, which
/// is maintained in the light form)
/// leaves the created sets alone and clears the marker; it never keeps it over a wrong set.
#[test]
fn a_light_write_over_a_changed_status_clears_the_marker() {
    let kernel = fixture(6);
    assert!(backfill(&kernel));
    // Close item 4 behind the ledger's back (no maintenance, the marker kept).
    let item = rows(&select(
        &kernel,
        &format!(
            "SELECT ?s WHERE {{ GRAPH <{G}> {{ ?s <https://ikigai-rs.dev/ns/ledger#number> 4 }} }}"
        ),
    ))[0]["s"]["value"]
        .as_str()
        .unwrap()
        .to_string();
    sink(
        &kernel,
        "urn:iki:store:update",
        &[
            (
                "content",
                &format!(
                    "DELETE {{ GRAPH <{G}> {{ <{item}> <{s}> ?o }} }} INSERT {{ GRAPH <{G}> {{ <{item}> <{s}> <https://ikigai-rs.dev/ns/ledger#closed> }} }} WHERE {{ GRAPH <{G}> {{ <{item}> <{s}> ?o }} }}",
                    s = "https://ikigai-rs.dev/ns/ledger#status"
                ),
            ),
            ("graph", G),
        ],
    );
    assert!(marker_present(&kernel));
    sink(
        &kernel,
        "urn:iki:ledger:comment",
        &[("item", "4"), ("content", "c"), ("author", "a")],
    );
    assert!(
        !marker_present(&kernel),
        "the light write found the open-created place wrong and cleared the marker"
    );
}

/// Rework 5, point 9: a forged cursor is refused with InvalidArgument, never sliced. The first
/// is the hex of `v1|default|open-modified|a` and ten `é`: before the check, the page walk cut
/// its key inside a multi-byte character and panicked.
#[test]
fn a_forged_cursor_is_refused() {
    let kernel = fixture(4);
    assert!(backfill(&kernel));
    let hex = |raw: &str| -> String { raw.bytes().map(|b| format!("{b:02x}")).collect() };
    let digits = "1".repeat(35);
    for raw in [
        format!("v1|default|open-modified|a{}", "é".repeat(10)),
        "v1|default|open-modified|aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
        format!(
            "v1|default|open-modified|{}|urn:iki:ledger:default:item:x",
            "1".repeat(34)
        ),
        format!("v1|default|open-modified|{digits}|urn:iki:ledger:other:item:x"),
        format!("v1|default|open-modified|{digits}|urn:iki:ledger:default:item:x>y"),
        format!("v1|default|open-modified|{digits}"),
    ] {
        let answer = try_verb(
            &kernel,
            Verb::Source,
            "urn:iki:ledger:items",
            &[("as", "application/json"), ("cursor", &hex(&raw))],
        );
        assert!(
            matches!(answer, Err(Error::InvalidArgument { ref name, .. }) if name == "cursor"),
            "{raw}: {answer:?}"
        );
    }
}

/// A comment body that quotes an item IRI holding a quote (`<urn:iki:ledger:default:item:a"b>`)
/// names no item: the writer passes the IRI of the item it comments on, and nothing scans the
/// update's text (ledger #4995, rework 5 point 4). Before, the scan took `a"b` for an item, the
/// place read could not be parsed and every such comment cleared the marker, so any commenter
/// could turn the ordered listing off.
#[test]
fn a_comment_quoting_a_malformed_item_iri_lands_and_keeps_the_marker() {
    let body = "see <urn:iki:ledger:default:item:a\"b> and <urn:iki:ledger:default:item:3>";
    maintained(&fixture(6), "comment quoting an IRI", |k| {
        sink(
            k,
            "urn:iki:ledger:comment",
            &[("item", "1"), ("content", body), ("author", "a")],
        );
    });
    let kernel = fixture(3);
    assert!(backfill(&kernel));
    sink(
        &kernel,
        "urn:iki:ledger:comment",
        &[("item", "2"), ("content", body), ("author", "a")],
    );
    assert!(marker_present(&kernel), "the comment cleared the marker");
    let item = source(&kernel, "urn:iki:ledger:item:2", &[]);
    assert!(
        item.contains("item:a\\\"b") || item.contains("item:a\"b"),
        "the comment did not land: {item}"
    );
}

/// Rework 5, point 5: a `blocks` link between two open, keyed items names both, lands, and
/// leaves the sets equal to a backfill. At 95bbb1c the store refused its whole update (1,043
/// algebra nodes against 1,024); with the maintenance rewritten it is 399.
#[test]
fn a_link_between_two_open_items_lands_and_maintains_the_sets() {
    maintained(&fixture(6), "link", |k| {
        try_verb(
            k,
            Verb::Sink,
            "urn:iki:ledger:link",
            &[("item", "1"), ("content", "2"), ("type", "blocks")],
        )
        .expect("the link lands");
    });
}

/// `n` open items, then each closed the way a release before `closedAt` closed it (status
/// only, through the store's own door, which the ledger's maintenance does not see), then a
/// backfill: the closedAt migration's input, with the marker present.
fn legacy_closed(n: usize) -> Kernel {
    let kernel = kernel_on();
    for i in 1..=n {
        let iri = append_iri(&kernel, &format!("Legacy {i}"), &[]);
        let status = format!("<{NS}status>");
        let update = format!(
            "DELETE {{ GRAPH <{G}> {{ <{iri}> {status} ?old }} }} \
             INSERT {{ GRAPH <{G}> {{ <{iri}> {status} <{NS}closed> }} }} \
             WHERE {{ GRAPH <{G}> {{ <{iri}> {status} ?old }} }}"
        );
        sink(
            &kernel,
            "urn:iki:store:graph-update",
            &[("graph", G), ("content", &update)],
        );
    }
    assert!(backfill(&kernel));
    kernel
}

/// Rework 5, point 5: the closedAt migration names every item of its chunk. At the cap
/// (`order::MAINTAINED_ITEMS`) it maintains them in its one update and the marker stays.
#[test]
fn the_closed_at_migration_at_the_cap_maintains_the_sets() {
    let kernel = legacy_closed(order::MAINTAINED_ITEMS);
    maintained(&kernel, "closedAt migration at the cap", |k| {
        let answer = sink(
            k,
            "urn:iki:ledger:backfill-closed-at",
            &[("content", "all")],
        );
        assert_eq!(
            answer,
            format!("backfilled {} items\n", order::MAINTAINED_ITEMS)
        );
    });
}

/// Rework 5, point 5: one item over the cap, the migration lands (every item dated) and clears
/// the marker instead of maintaining, so cursors are refused and the listing falls back to
/// today's query. Maintained, its chunk of 400 closed items would carry 60,800 algebra nodes
/// (145,600 at 95bbb1c), far past the store's 1,024.
#[test]
fn the_closed_at_migration_over_the_cap_lands_and_clears_the_marker() {
    let n = order::MAINTAINED_ITEMS + 1;
    let kernel = legacy_closed(n);
    let answer = sink(
        &kernel,
        "urn:iki:ledger:backfill-closed-at",
        &[("content", "all")],
    );
    assert_eq!(answer, format!("backfilled {n} items\n"));
    assert!(
        !marker_present(&kernel),
        "over the cap the marker is cleared"
    );
    let page = doc(&kernel, &[("status", "all")]);
    assert_eq!(ids(&page).len(), n);
    assert!(page.get("cursor").is_none_or(|c| c.is_null()));
}

/// The store's algebra nodes, operations and text bytes of one update's text.
fn update_cost(text: &str) -> (usize, usize, usize) {
    let update = spargebra::SparqlParser::new()
        .parse_update(text)
        .expect("the writer's update parses");
    (
        ikigai_store::budget::measure_update(&update).nodes(),
        update.operations.len(),
        text.len(),
    )
}

/// The largest update `write` sends through the store's scoped door, whole: the writer's own
/// operations and the maintenance appended to them. Recorded before the store parses it, so a
/// write the store refuses is measured too.
fn largest_update(kernel: &Kernel, write: impl Fn(&Kernel)) -> (usize, usize, usize) {
    order::test_hooks::record_updates();
    write(kernel);
    order::test_hooks::recorded()
        .iter()
        .map(|u| update_cost(u))
        .max()
        .expect("the write sent an update")
}

/// Rework 5, third session, point A: each common writer's whole update, measured with the
/// store's own counter (`ikigai_store::budget::measure_update`) against its 1,024 algebra
/// nodes, and the cap it decides. The figures are the PR's table; `--nocapture` prints them.
/// At 95bbb1c they were 317, 566, 1,022 and 1,043 nodes: the link was refused, and a close sat
/// two nodes under the bound. Now 194, 244, 700 and 399.
#[test]
fn the_writers_whole_updates_fit_the_stores_algebra_bound() {
    const SPARE: usize = 100;
    let bound = ikigai_store::budget::MAX_ALGEBRA_NODES;
    let kernel = fixture(6);
    assert!(backfill(&kernel));
    // (writer, items it names, its largest whole update)
    let table = [
        (
            "append (a new item)",
            1,
            largest_update(&kernel, |k| {
                append(k, "New", &[]);
            }),
        ),
        (
            "comment on an open keyed item",
            1,
            largest_update(&kernel, |k| {
                sink(
                    k,
                    "urn:iki:ledger:comment",
                    &[("item", "1"), ("content", "c"), ("author", "a")],
                );
            }),
        ),
        (
            "close of an open keyed item",
            1,
            largest_update(&kernel, |k| {
                sink(k, "urn:iki:ledger:close", &[("item", "2")]);
            }),
        ),
        (
            "blocks link between two open keyed items",
            2,
            largest_update(&kernel, |k| {
                sink(
                    k,
                    "urn:iki:ledger:link",
                    &[("item", "4"), ("content", "5"), ("type", "blocks")],
                );
            }),
        ),
    ];
    for (name, _, (nodes, operations, bytes)) in &table {
        eprintln!("{name}: {nodes} algebra nodes, {operations} operations, {bytes} bytes");
    }
    // The dearest item's maintenance: an open, keyed one, in all four sets.
    let at: Vec<String> = [
        Set::AllModified,
        Set::OpenModified,
        Set::AllCreated,
        Set::OpenCreated,
    ]
    .iter()
    .map(|set| {
        format!(
            "{} {}|urn:iki:ledger:default:item:9",
            order::node("default", *set, "202612220931"),
            "7".repeat(35)
        )
    })
    .collect();
    let (per_item, _, _) = update_cost(&order::test_hooks::maintenance(G, "default", "9", &at));
    eprintln!("one open keyed item's maintenance: {per_item} algebra nodes");
    // Every writer, its own operations kept, naming up to the cap: at least SPARE nodes left.
    // One more item would take the dearest writer past that: the cap is the largest that fits.
    let with = |items: usize| {
        table
            .iter()
            .map(|(_, named, (nodes, _, _))| nodes + items.saturating_sub(*named) * per_item)
            .max()
            .unwrap()
    };
    let cap = order::MAINTAINED_ITEMS;
    assert!(with(cap) + SPARE <= bound, "{} at the cap", with(cap));
    assert!(with(cap + 1) + SPARE > bound, "{} one over", with(cap + 1));
}

/// A clock a test can move forward, ticking a second a reading like `TickingClock`.
#[derive(Clone)]
struct JumpClock(Arc<std::sync::atomic::AtomicU64>);

impl ikigai_core::Clock for JumpClock {
    fn now(&self) -> ikigai_core::Time {
        ikigai_core::Time::from_millis(self.0.fetch_add(1_000, std::sync::atomic::Ordering::SeqCst))
    }
}

/// Rework 5, point 8: the request token's stale-record removal, its settle and the receipt
/// sweep write only `…:replay:` nodes, which hold no item and no part of the ordered sets, so
/// they keep the marker (they used to clear it on every run). Each is seen to run: the stale
/// removal and the sweep each send an update deleting a `replay:` node's quads.
#[test]
fn replay_records_and_their_sweep_keep_the_marker() {
    let clock = JumpClock(Arc::new(std::sync::atomic::AtomicU64::new(
        1_789_430_400_000,
    )));
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            SpaceConfig::default().ordered_listing(true),
        )) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(clock.clone()));
    let jump = || {
        clock
            .0
            .fetch_add(25 * 3_600_000, std::sync::atomic::Ordering::SeqCst);
    };
    for i in 1..=3 {
        append(&kernel, &format!("Item {i}"), &[]);
    }
    let comment = |k: &Kernel| {
        sink(
            k,
            "urn:iki:ledger:comment",
            &[
                ("item", "1"),
                ("content", "keyed"),
                ("author", "a"),
                ("idempotency-key", "a-token-for-point-8"),
            ],
        );
    };
    let removes_a_record = |updates: &[String]| {
        updates.iter().any(|u| {
            u.starts_with("DELETE") && u.contains(":replay:") && !u.contains(order::ORDER_AT)
        })
    };
    maintained(&kernel, "keyed comment", comment);
    // The record has expired: the same token again removes it first, then comments.
    jump();
    order::test_hooks::record_updates();
    maintained(&kernel, "stale-token removal", comment);
    assert!(
        removes_a_record(&order::test_hooks::recorded()),
        "the stale record was not removed"
    );
    // Both records expire; the sweep removes them.
    jump();
    jump();
    order::test_hooks::record_updates();
    maintained(&kernel, "replay receipt sweep", |k| {
        sink(k, "urn:iki:ledger:sweep-replays", &[]);
    });
    assert!(
        removes_a_record(&order::test_hooks::recorded()),
        "the sweep removed nothing"
    );
}

/// Rework 5, point 6: step 5 fires. Item 2 is given, through the store's own door (which the
/// ledger's maintenance does not see), a value that keeps it out of the sets: a second
/// `created`, `number` or `status`, or a `created` or `number` the listing does not take as
/// canonical. A comment on it then lands, maintains it nowhere, and clears the marker, so the
/// listing falls back to today's query, which never shows the item twice. (Keyed per value,
/// as the maintenance did before, an item with two `created` stood twice in a created set.)
#[test]
fn step_5_clears_the_marker_when_an_item_belongs_in_a_set_it_is_missing_from() {
    // `ITEM` stands for item 2's IRI, which each fixture mints afresh.
    let item = "ITEM";
    let xsd = "http://www.w3.org/2001/XMLSchema#";
    let cases = [
        (
            "a second created",
            format!("INSERT DATA {{ GRAPH <{G}> {{ <{item}> <{DCT}created> \"2020-01-01T00:00:00Z\"^^<{xsd}dateTime> }} }}"),
        ),
        (
            "a second number",
            format!("INSERT DATA {{ GRAPH <{G}> {{ <{item}> <{NS}number> 99 }} }}"),
        ),
        (
            "a second status",
            format!("INSERT DATA {{ GRAPH <{G}> {{ <{item}> <{NS}status> <{NS}closed> }} }}"),
        ),
        (
            "a created before 1970",
            format!(
                "DELETE {{ GRAPH <{G}> {{ <{item}> <{DCT}created> ?c }} }} \
                 INSERT {{ GRAPH <{G}> {{ <{item}> <{DCT}created> \"1969-12-31T23:59:59Z\"^^<{xsd}dateTime> }} }} \
                 WHERE {{ GRAPH <{G}> {{ <{item}> <{DCT}created> ?c }} }}"
            ),
        ),
        (
            "a number of 19 digits",
            format!(
                "DELETE {{ GRAPH <{G}> {{ <{item}> <{NS}number> ?n }} }} \
                 INSERT {{ GRAPH <{G}> {{ <{item}> <{NS}number> 1234567890123456789 }} }} \
                 WHERE {{ GRAPH <{G}> {{ <{item}> <{NS}number> ?n }} }}"
            ),
        ),
        (
            "a number that is a string",
            format!(
                "DELETE {{ GRAPH <{G}> {{ <{item}> <{NS}number> ?n }} }} \
                 INSERT {{ GRAPH <{G}> {{ <{item}> <{NS}number> \"2\" }} }} \
                 WHERE {{ GRAPH <{G}> {{ <{item}> <{NS}number> ?n }} }}"
            ),
        ),
    ];
    for (name, change) in cases {
        let kernel = fixture(6);
        let found = select(
            &kernel,
            &format!("SELECT ?i WHERE {{ GRAPH <{G}> {{ ?i a <{NS}Item> ; <{NS}number> 2 }} }}"),
        );
        let item = rows(&found)[0]["i"]["value"].as_str().unwrap().to_string();
        let item = item.as_str();
        let change = change.replace("<ITEM>", &format!("<{item}>"));
        assert!(backfill(&kernel), "{name}: backfill");
        sink(
            &kernel,
            "urn:iki:store:graph-update",
            &[("graph", G), ("content", &change)],
        );
        assert!(
            marker_present(&kernel),
            "{name}: the store's door kept the marker"
        );
        sink(
            &kernel,
            "urn:iki:ledger:comment",
            &[("item", item), ("content", "lands"), ("author", "a")],
        );
        assert!(!marker_present(&kernel), "{name}: step 5 did not fire");
        consistent(&kernel);
        // The modified sets no longer hold it. A comment is maintained in the light form
        // (round 8 point 3), which leaves the created places where they were: with the marker
        // gone they are read by nothing, and the backfill (ledger #4996) clears and rebuilds,
        // as after a guard failure.
        assert!(
            !projection(&kernel)
                .iter()
                .any(|q| q.contains(item) && q.contains("-modified:")),
            "{name}: item 2 is still in the modified sets"
        );
        let item_text = source(&kernel, item, &[("as", "text/plain")]);
        assert!(
            item_text.contains("lands"),
            "{name}: the comment did not land"
        );
        for shape in [
            vec![("status", "all")],
            vec![("status", "all"), ("sort", "created")],
        ] {
            let mut args = shape.clone();
            args.push(("limit", "50"));
            let page = doc(&kernel, &args);
            assert!(page.get("cursor").is_none_or(|c| c.is_null()), "{name}");
            let seen = ids(&page).iter().filter(|i| i.as_str() == item).count();
            // Never twice. With the marker gone the page IS today's query: it lists an item
            // with two `created` or two `status` once, by its `MIN`/`MAX`, and leaves out one
            // whose number it cannot read, as it always has.
            assert!(
                seen <= 1,
                "{name} {shape:?}: item 2 appears {seen} times in {:?}",
                ids(&page)
            );
            if name.contains("created") || name.contains("status") {
                assert_eq!(seen, 1, "{name} {shape:?}: item 2 is not listed");
            }
        }
    }
}

/// A ledger with the switch on over its own clock.
fn kernel_with_clock(clock: Arc<dyn ikigai_core::Clock>) -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            SpaceConfig::default().ordered_listing(true),
        )) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(clock)
}

/// A clock that advances a fixed step per reading.
struct StepClock(std::sync::atomic::AtomicU64, u64);

impl ikigai_core::Clock for StepClock {
    fn now(&self) -> ikigai_core::Time {
        ikigai_core::Time::from_millis(
            self.0
                .fetch_add(self.1, std::sync::atomic::Ordering::SeqCst),
        )
    }
}

/// Rework 5, point 7 (rework 4 point 6): a clock step of 1,250 ms leaves fractions (`.5Z`,
/// and `.25Z` or `.75Z` as the reads fall) in `created` and `modified`; every writer's
/// maintenance keys them exactly as a fresh backfill does, and the walk equals today's query.
#[test]
fn a_clock_step_leaving_a_fraction_keys_like_a_backfill() {
    let kernel = kernel_with_clock(Arc::new(StepClock(
        std::sync::atomic::AtomicU64::new(1_789_430_400_000),
        1_250,
    )));
    for i in 1..=6 {
        append(&kernel, &format!("Item {i}"), &[]);
    }
    let times = select(
        &kernel,
        &format!("SELECT ?t WHERE {{ GRAPH <{G}> {{ ?i a <{NS}Item> ; <{DCT}created> ?t }} }}"),
    );
    // A write reads the clock many times, so which fractions land depends on how many; a
    // fraction must, and the keys then hold it (`…02.5Z` is `…02500`).
    assert!(
        [".25Z", ".5Z", ".75Z"].iter().any(|f| times.contains(f)),
        "no fractional time: {times}"
    );
    maintained(&kernel, "comment at a fraction", |k| {
        sink(
            k,
            "urn:iki:ledger:comment",
            &[("item", "2"), ("content", "c"), ("author", "a")],
        );
    });
    maintained(&kernel, "close at a fraction", |k| {
        sink(k, "urn:iki:ledger:close", &[("item", "3")]);
    });
    maintained(&kernel, "edit at a fraction", |k| {
        sink(k, "urn:iki:ledger:item:4", &[("content", "Retitled")]);
    });
    maintained(&kernel, "append at a fraction", |k| {
        append(k, "Late", &[]);
    });
}

/// Rework 5, point 7: two items created in one minute share the created sets' minute leaf.
/// Written concurrently, one LEAVES the open-created leaf (closed) while the other ENTERS it
/// (reopened), in rounds that swap them: every write lands, the marker stays (each guard is on
/// its own item's place, which the other write does not move), and the sets equal a backfill.
#[test]
fn two_items_sharing_a_minute_leaf_leave_and_enter_it_concurrently() {
    let kernel = Arc::new(fixture(2));
    sink(&kernel, "urn:iki:ledger:close", &[("item", "2")]);
    assert!(backfill(&kernel));
    let status = |k: &Kernel, n: &str| -> String {
        source(
            k,
            &format!("urn:iki:ledger:item:{n}"),
            &[("as", "application/json")],
        )
    };
    for round in 0..4 {
        let (leaving, entering) = if round % 2 == 0 {
            ("1", "2")
        } else {
            ("2", "1")
        };
        std::thread::scope(|scope| {
            let k = Arc::clone(&kernel);
            scope.spawn(move || {
                sink(&k, "urn:iki:ledger:close", &[("item", leaving)]);
            });
            let k = Arc::clone(&kernel);
            scope.spawn(move || {
                sink(&k, "urn:iki:ledger:reopen", &[("item", entering)]);
            });
        });
        assert!(
            status(&kernel, leaving).contains("closed"),
            "round {round}: the close of #{leaving} did not land"
        );
        assert!(
            status(&kernel, entering).contains("\"open\""),
            "round {round}: the reopen of #{entering} did not land"
        );
        assert!(
            marker_present(&kernel),
            "round {round}: the marker was cleared"
        );
        consistent(&kernel);
        let after = projection(&kernel);
        assert!(backfill(&kernel));
        assert_eq!(after, projection(&kernel), "round {round}");
    }
}

/// The `orderAt` values of the item `iri` in the projection: `(leaf node, member)`.
fn place_of(kernel: &Kernel, iri: &str) -> Vec<(String, String)> {
    let id = iri.rsplit(':').next().unwrap();
    let head = format!(
        "{} {} ",
        order::item_subject("default", id),
        order::ORDER_AT
    );
    projection(kernel)
        .iter()
        .filter_map(|q| q.strip_prefix(&head))
        .map(|at| {
            let (leaf, member) = at.split_once(' ').unwrap();
            (leaf.to_string(), member.to_string())
        })
        .collect()
}

/// The trie edge `parent -seg-> child` as `projection` prints it, for the node IRI `child`.
fn edge_into(child: &str, cut: usize) -> String {
    let (base, digits) = child.split_at(child.len() - cut);
    let parent_len = match cut {
        12 => 10,
        10 => 8,
        8 => 6,
        6 => 4,
        _ => 0,
    };
    format!(
        "{base}{} {} {}",
        &digits[..parent_len],
        order::CHILD,
        &digits[parent_len..]
    )
}

/// Rework 5, point 7: a sole member leaving its leaf prunes that leaf's edges, up to the node
/// another member still needs; a member leaving a shared leaf keeps its edges.
#[test]
fn a_sole_member_prunes_its_leaf_and_a_shared_leaf_keeps_its_edges() {
    let clock = JumpClock(Arc::new(std::sync::atomic::AtomicU64::new(
        1_789_430_400_000,
    )));
    let kernel = kernel_with_clock(Arc::new(clock.clone()));
    // A alone in its hour; C and D in one later minute of the same day.
    let a = append_iri(&kernel, "A", &[]);
    clock
        .0
        .fetch_add(2 * 3_600_000, std::sync::atomic::Ordering::SeqCst);
    let c = append_iri(&kernel, "C", &[]);
    let d = append_iri(&kernel, "D", &[]);
    assert!(backfill(&kernel));
    let open_leaf = |iri: &str, set: Set| -> String {
        place_of(&kernel, iri)
            .into_iter()
            .map(|(leaf, _)| leaf)
            .find(|leaf| leaf.contains(&format!(":set:{}:", set.name())))
            .unwrap()
    };
    let a_leaf = open_leaf(&a, Set::OpenCreated);
    let c_leaf = open_leaf(&c, Set::OpenCreated);
    assert_eq!(
        c_leaf,
        open_leaf(&d, Set::OpenCreated),
        "C and D share a leaf"
    );
    let a_hour = &a_leaf[..a_leaf.len() - 2];
    let c_hour = &c_leaf[..c_leaf.len() - 2];
    assert_ne!(a_hour, c_hour);
    // A was the sole member: its leaf's edge, its hour's edge, and nothing below are gone;
    // the day node, which C and D still need, keeps its edge to their hour.
    maintained(&kernel, "close of a sole member", |k| {
        sink(k, "urn:iki:ledger:close", &[("item", "1")]);
    });
    let quads = projection(&kernel);
    let has = |q: &str| quads.iter().any(|x| x == q);
    assert!(
        !has(&edge_into(&a_leaf, 12)),
        "A's leaf edge was not pruned"
    );
    assert!(!has(&edge_into(a_hour, 10)), "A's hour edge was not pruned");
    assert!(
        !quads
            .iter()
            .any(|q| q.starts_with(&format!("{a_leaf} ")) || q.starts_with(&format!("{a_hour} "))),
        "A's nodes still hold quads"
    );
    assert!(has(&edge_into(c_hour, 10)), "the shared day lost C's hour");
    // C leaves a leaf D still holds: the leaf and its edges stay, with D's member.
    maintained(&kernel, "close of a shared member", |k| {
        sink(k, "urn:iki:ledger:close", &[("item", "2")]);
    });
    let quads = projection(&kernel);
    let has = |q: &str| quads.iter().any(|x| x == q);
    assert!(
        has(&edge_into(&c_leaf, 12)),
        "the shared leaf lost its edge"
    );
    assert!(has(&edge_into(c_hour, 10)), "the shared hour lost its edge");
    let d_member = place_of(&kernel, &d)
        .into_iter()
        .find(|(leaf, _)| *leaf == c_leaf)
        .expect("D is still in the shared leaf");
    assert!(has(&format!(
        "{} {} {}",
        d_member.0,
        order::MEMBER,
        d_member.1
    )));
    assert!(place_of(&kernel, &c)
        .iter()
        .all(|(leaf, _)| *leaf != c_leaf));
}

/// The marker's clear, as `update_in` appends it in place of the maintenance: its algebra nodes.
fn invalidation_nodes() -> usize {
    let text = format!(
        "DELETE WHERE {{ GRAPH <{G}> {{ <{}> <{}> ?o }} }}",
        order::marker("default"),
        order::VALID
    );
    update_cost(&text).0
}

/// After a write, either the marker stayed and the sets equal a backfill, or it was cleared.
fn consistent_or_cleared(kernel: &Kernel, name: &str) {
    if marker_present(kernel) {
        let after = projection(kernel);
        assert!(backfill(kernel), "{name}: re-backfill");
        assert_eq!(after, projection(kernel), "{name}: differs from a backfill");
    }
}

/// Rework 6, point 2 (a): a `done` close of an open, claimed item that has a close condition,
/// sent with `if_digest`, with a waiter in its claim queue: one of the largest updates a common
/// writer sends. It lands with the switch on. Since the merge of main's guarded close (round 8)
/// its maintained update is past the store's algebra bound, so it is sent again with the
/// marker's clear; `--nocapture` prints its whole update's algebra nodes (the PR's table).
#[test]
fn a_conditioned_close_with_if_digest_and_a_waiter_lands() {
    let kernel = fixture(6);
    // Item 7 waits on its child 8, which is done.
    append(&kernel, "Parent", &[]);
    append(&kernel, "Child", &[]);
    let condition = "@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         [] a ledger:Condition ;\n   ledger:requires [ rdfs:label \"each child is done\" ; \
         ledger:partyLink ledger:parent ] .";
    sink(
        &kernel,
        "urn:iki:ledger:item:7:condition",
        &[("content", condition)],
    );
    sink(
        &kernel,
        "urn:iki:ledger:link",
        &[("item", "8"), ("content", "7"), ("type", "parent")],
    );
    sink(&kernel, "urn:iki:ledger:close", &[("item", "8")]);
    sink(
        &kernel,
        "urn:iki:ledger:claim",
        &[("item", "7"), ("content", "lane-a")],
    );
    sink(
        &kernel,
        "urn:iki:ledger:wait:item:7",
        &[("content", "lane-b")],
    );
    assert!(backfill(&kernel));
    let item: serde_json::Value = serde_json::from_str(&source(
        &kernel,
        "urn:iki:ledger:item:7",
        &[("as", "application/json")],
    ))
    .unwrap();
    let digest = item["item"]["digest"]
        .as_str()
        .expect("a digest")
        .to_string();
    order::test_hooks::record_updates();
    sink(
        &kernel,
        "urn:iki:ledger:close",
        &[("item", "7"), ("reason", "done"), ("if_digest", &digest)],
    );
    let sent = order::test_hooks::recorded();
    let first = update_cost(sent.first().expect("the close sent an update"));
    eprintln!(
        "conditioned close with if_digest and a waiter: {} algebra nodes, {} operations, {} bytes \
         (maintenance included; {} sends)",
        first.0,
        first.1,
        first.2,
        sent.len()
    );
    // Round 8: since main's guarded close (ledger #5487) this close is 1,041 algebra nodes with
    // its maintenance, past the store's 1,024 (it was 1,011 before the merge). The store refuses
    // that update before executing it, and `update_in` sends the close's own update again with
    // the marker's clear: the close lands and the listing falls back.
    assert!(
        first.0 > ikigai_store::budget::MAX_ALGEBRA_NODES,
        "{} algebra nodes now fits: restore the single-send assertion",
        first.0
    );
    assert_eq!(sent.len(), 2, "the maintained update, then the resend");
    let status = source(&kernel, "urn:iki:ledger:item:7", &[]);
    assert!(status.lines().next().unwrap().contains("done"), "{status}");
    assert!(!marker_present(&kernel), "the resend cleared the marker");
    consistent_or_cleared(&kernel, "conditioned close");
}

/// The `about` Sink's targets for the test below: enough that its own update (without the
/// maintenance) is between 871 and 1,022 algebra nodes, so the maintenance takes it past the
/// store's 1,024.
const ABOUT_TARGETS: usize = 110;

/// Rework 6, point 2 (b): an `about` Sink with many targets (one operation each) whose own
/// update fits the store's bound but not beside one item's maintenance. It lands today; with
/// the switch on it lands too, and clears the marker: the store refused the maintained update
/// before executing it, and `update_in` sent the writer's own update again with the clear.
#[test]
fn an_about_sink_too_large_to_maintain_lands_and_clears_the_marker() {
    let kernel = fixture(6);
    assert!(backfill(&kernel));
    let targets: Vec<String> = (0..ABOUT_TARGETS)
        .map(|i| format!("urn:test:about:{i}"))
        .collect();
    order::test_hooks::record_updates();
    sink(
        &kernel,
        "urn:iki:ledger:item:1:about",
        &[("content", &targets.join(" "))],
    );
    let sent = order::test_hooks::recorded();
    let costs: Vec<_> = sent.iter().map(|u| update_cost(u)).collect();
    eprintln!("about with {ABOUT_TARGETS} targets: {costs:?}");
    let own = costs.last().unwrap().0 - invalidation_nodes();
    assert!(
        (871..=1_022).contains(&own),
        "its own update is {own} nodes"
    );
    assert_eq!(sent.len(), 2, "maintained first, then cleared");
    assert!(costs[0].0 > ikigai_store::budget::MAX_ALGEBRA_NODES);
    assert!(!marker_present(&kernel), "the marker is cleared");
    let q = format!(
        "SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{G}> {{ ?i <{}> ?t }} }}",
        ikigai_ledger::vocabulary::ABOUT
    );
    let answer = select(&kernel, &q);
    assert!(
        answer.contains(&format!("\"{ABOUT_TARGETS}\"")),
        "every target landed: {answer}"
    );
}

/// Rework 6, point 4: the offers sweep's removal of lapsed places writes only the places' own
/// quads, so it keeps the marker even when it names three items (it used to clear it), and the
/// sets still equal a backfill.
#[test]
fn an_offers_sweep_removing_lapsed_places_on_three_items_keeps_the_marker() {
    let clock = JumpClock(Arc::new(std::sync::atomic::AtomicU64::new(
        1_789_430_400_000,
    )));
    let kernel = kernel_with_clock(Arc::new(clock.clone()));
    for i in 1..=4 {
        append(&kernel, &format!("Item {i}"), &[]);
    }
    for item in ["1", "2", "3"] {
        sink(
            &kernel,
            "urn:iki:ledger:claim",
            &[("item", item), ("content", "lane-a")],
        );
        sink(
            &kernel,
            &format!("urn:iki:ledger:wait:item:{item}"),
            &[("content", "lane-b"), ("ttl", "1m")],
        );
    }
    // Every place has lapsed by now; the claims are still held.
    clock
        .0
        .fetch_add(3_600_000, std::sync::atomic::Ordering::SeqCst);
    maintained(&kernel, "offers sweep", |k| {
        let answer = sink(k, "urn:iki:ledger:offers", &[]);
        assert!(answer.contains("removed 3 lapsed place(s)"), "{answer}");
    });
}

/// Rework 6, point 4: a purge writes only the tombstone's purge fields, so it keeps the marker
/// (it used to clear it on every run), and the sets still equal a backfill.
#[test]
fn a_purge_keeps_the_marker() {
    let kernel = fixture(6);
    delete(&kernel, "urn:iki:ledger:item:5", &[]);
    maintained(&kernel, "purge", |k| {
        let answer = delete(k, "urn:iki:ledger:purge", &[("content", "5")]);
        assert!(answer.contains("destroyed"), "{answer}");
    });
}

/// Rework 7, point 6: the text-bound branch of `update_in`. A comment whose own update fits the
/// store's 1 MiB text bound, but not beside its item's maintenance (about 18 KB), is never sent
/// with the maintenance: `update_in` sees the extended text is past `MAX_SPARQL_BYTES` and sends
/// the writer's own update once, with the marker's clear. It lands and the marker is cleared.
#[test]
fn a_comment_too_large_to_maintain_lands_once_and_clears_the_marker() {
    let kernel = fixture(6);
    let bound = ikigai_store::limits::MAX_SPARQL_BYTES;
    assert!(backfill(&kernel));
    // Measure the comment's OWN update per body byte: the text before the first operation on an
    // `order:` node, which is where the maintenance or the marker's clear begins.
    let own = |text: &str| -> usize {
        let first = text
            .find(":order:")
            .expect("the maintenance names order: nodes");
        text[..first].rfind(" ;\n").expect("an operation boundary")
    };
    let probe = |len: usize| -> usize {
        order::test_hooks::record_updates();
        sink(
            &kernel,
            "urn:iki:ledger:comment",
            &[
                ("item", "1"),
                ("content", &"x".repeat(len)),
                ("author", "a"),
            ],
        );
        let sent = order::test_hooks::recorded();
        assert_eq!(sent.len(), 1);
        own(&sent[0])
    };
    let (small, large) = (probe(1_000), probe(2_000));
    let per_byte = (large - small) / 1_000;
    assert!(per_byte >= 1, "the body appears in the update");
    let overhead = small - per_byte * 1_000;
    // Leave 4,000 bytes under the bound: more than the marker's clear (about 146 bytes), far
    // less than one item's maintenance.
    let len = (bound - 4_000 - overhead) / per_byte;
    assert!(marker_present(&kernel), "the probes kept the marker");
    order::test_hooks::record_updates();
    sink(
        &kernel,
        "urn:iki:ledger:comment",
        &[
            ("item", "1"),
            ("content", &"y".repeat(len)),
            ("author", "a"),
        ],
    );
    let sent = order::test_hooks::recorded();
    eprintln!(
        "comment of {len} body bytes: {:?} bytes sent",
        sent.iter().map(String::len).collect::<Vec<_>>()
    );
    assert_eq!(sent.len(), 1, "sent once, already cleared");
    assert!(sent[0].len() <= bound, "{} bytes", sent[0].len());
    assert!(
        own(&sent[0]) > bound - 5_000,
        "its own update ({} bytes) leaves no room for a maintenance",
        own(&sent[0])
    );
    assert!(
        sent[0].trim_end().ends_with(&format!(
            "DELETE WHERE {{ GRAPH <{G}> {{ <{}> <{}> ?o }} }}",
            order::marker("default"),
            order::VALID
        )),
        "the update ends with the marker's clear: {}",
        &sent[0][sent[0].len() - 300..]
    );
    assert!(!marker_present(&kernel), "the marker is cleared");
    let q = format!("ASK {{ GRAPH <{G}> {{ ?c ?p ?body FILTER(STRLEN(?body) = {len}) }} }}");
    assert!(select(&kernel, &q).contains("true"), "the comment landed");
}

/// Round 8, point 2: the writers main gained since the branch began, each with the switch on.
/// A question asked, answered (a note with `answers=`) and withdrawn (a hand-back); a
/// checkpoint; and a close with `if_claim_digest`. Each keeps the marker and leaves the sets
/// equal to a fresh backfill.
#[test]
fn mains_new_writers_maintain_the_sets() {
    let kernel = fixture(6);
    let claim = |k: &Kernel, item: &str| {
        sink(
            k,
            "urn:iki:ledger:claim",
            &[("item", item), ("content", "worker-1")],
        );
    };
    claim(&kernel, "2");
    claim(&kernel, "4");
    let question = std::cell::RefCell::new(String::new());
    maintained(&kernel, "ask", |k| {
        let answer = sink(
            k,
            "urn:iki:ledger:comment",
            &[
                ("item", "2"),
                ("content", "Which?"),
                ("asks", "true"),
                ("epoch", "1"),
            ],
        );
        let iri = answer
            .split(['(', ')'])
            .nth(1)
            .expect("the answer names the question")
            .to_string();
        *question.borrow_mut() = iri;
    });
    maintained(&kernel, "answer", |k| {
        try_as(
            k,
            &Capability::scoped(vec![
                "urn:cap:ledger:read:default".to_string(),
                "urn:cap:ledger:comment:default".to_string(),
                "urn:cap:ledger:close:default".to_string(),
                "urn:cap:ledger:claim:default".to_string(),
                graph_read("default"),
                graph_write("default"),
            ])
            .with_principal("urn:iki:gonk:passkey:dispatcher")
            .unwrap(),
            Verb::Sink,
            "urn:iki:ledger:note",
            &[
                ("item", "2"),
                ("epoch", "1"),
                ("answers", question.borrow().as_str()),
                ("content", "This one."),
            ],
        )
        .unwrap();
    });
    maintained(&kernel, "withdraw (a hand-back ends the question)", |k| {
        sink(
            k,
            "urn:iki:ledger:comment",
            &[
                ("item", "4"),
                ("content", "Which?"),
                ("asks", "true"),
                ("epoch", "1"),
            ],
        );
        sink(
            k,
            "urn:iki:ledger:comment",
            &[
                ("item", "4"),
                ("content", "Giving up"),
                ("handback", "true"),
            ],
        );
    });
    claim(&kernel, "5");
    maintained(&kernel, "checkpoint", |k| {
        let body = serde_json::json!({
            "by": "agent",
            "status": "Half done.",
            "next": "Finish.",
            "work": "none",
        });
        sink(
            k,
            "urn:iki:ledger:checkpoint",
            &[
                ("item", "5"),
                ("epoch", "1"),
                ("content", &body.to_string()),
            ],
        );
    });
    maintained(&kernel, "close with if_claim_digest", |k| {
        let item: serde_json::Value = serde_json::from_str(&source(
            k,
            "urn:iki:ledger:item:5",
            &[("as", "application/json")],
        ))
        .unwrap();
        let digest = item["item"]["claim_digest"].as_str().unwrap().to_string();
        sink(
            k,
            "urn:iki:ledger:close",
            &[
                ("item", "5"),
                ("reason", "done"),
                ("if_claim_digest", &digest),
            ],
        );
    });
}

/// Round 8, point 2: delete and purge write their archive in batches since ledger #5513. The
/// batches go to the graveyard (and the session graph) only, never the live graph, which holds
/// the sets and the marker; the one live update is the commit, which names its item. So an item
/// whose comments pass 1 MiB is deleted, then purged, with the marker kept and the sets equal to
/// a backfill; and a live item purged at once the same.
#[test]
fn a_delete_and_a_purge_in_batches_maintain_the_sets() {
    let kernel = fixture(6);
    let big = "x".repeat(400 * 1024);
    for _ in 0..3 {
        sink(
            &kernel,
            "urn:iki:ledger:comment",
            &[("item", "2"), ("content", &big), ("author", "a")],
        );
    }
    maintained(&kernel, "a delete past 1 MiB", |k| {
        delete(k, "urn:iki:ledger:item:2", &[]);
    });
    maintained(&kernel, "its purge", |k| {
        let answer = delete(k, "urn:iki:ledger:purge", &[("content", "2")]);
        assert!(answer.contains("destroyed"), "{answer}");
    });
    for _ in 0..3 {
        sink(
            &kernel,
            "urn:iki:ledger:comment",
            &[("item", "4"), ("content", &big), ("author", "a")],
        );
    }
    maintained(&kernel, "a purge of a live item past 1 MiB", |k| {
        let answer = delete(k, "urn:iki:ledger:purge", &[("content", "4")]);
        assert!(answer.contains("destroyed"), "{answer}");
    });
}

/// Round 8, point 4: one cold page of `items` (limit 50, the default order) through the served
/// code, at `PROFILE_ITEMS` items (default 5,000) in a store at `PROFILE_DIR`, with the switch
/// on: first with the marker (the keyset page), then with the marker removed (the fallback,
/// which is main's own listing as merged into this branch). Five cold samples each: every
/// sample reopens the store. A measurement, not a check:
/// `PROFILE_DIR=… PROFILE_ITEMS=10000 cargo test --release --test ordered_listing measure_cold_page -- --ignored --nocapture`
#[test]
#[ignore = "a measurement: run by hand with --ignored --nocapture"]
fn measure_cold_page() {
    let dir = std::env::var("PROFILE_DIR").expect("PROFILE_DIR");
    let items: usize = std::env::var("PROFILE_ITEMS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5000);
    let open = || kernel_on_with(DurableStore::open(std::path::Path::new(&dir)).unwrap());
    {
        let kernel = open();
        let xsd = "http://www.w3.org/2001/XMLSchema#";
        let mut nq = String::new();
        for n in 1..=items {
            let iri = format!("urn:iki:ledger:default:item:p{n:08}");
            let t = |s: usize| {
                format!(
                    "\"2026-{:02}-{:02}T{:02}:{:02}:{:02}Z\"^^<{xsd}dateTime>",
                    1 + (s / 2_000_000) % 12,
                    1 + (s / 80_000) % 28,
                    (s / 3600) % 24,
                    (s / 60) % 60,
                    s % 60
                )
            };
            let status = if n % 3 == 0 { "closed" } else { "open" };
            for (p, o) in [
                (
                    format!("http://www.w3.org/1999/02/22-rdf-syntax-ns#type"),
                    format!("<{NS}Item>"),
                ),
                (format!("{NS}number"), format!("\"{n}\"^^<{xsd}integer>")),
                (format!("{NS}status"), format!("<{NS}{status}>")),
                (format!("{DCT}created"), t(n * 7)),
                (format!("{DCT}modified"), t(n * 7 + (n * 7919) % 50_000)),
                (format!("{DCT}title"), format!("\"Item {n}\"")),
            ] {
                nq.push_str(&format!("<{iri}> <{p}> {o} <{G}> .\n"));
            }
            if n % 2000 == 0 || n == items {
                sink(
                    &kernel,
                    "urn:iki:store:load",
                    &[("content", &nq), ("format", "application/n-quads")],
                );
                nq.clear();
            }
        }
        assert!(backfill(&kernel));
    }
    let sample = |label: &str| {
        let mut times = Vec::new();
        for _ in 0..5 {
            let kernel = open();
            let start = std::time::Instant::now();
            let page = source(&kernel, "urn:iki:ledger:items", &[("limit", "50")]);
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            assert!(page.contains("item(s)"), "{page}");
        }
        let mut sorted = times.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        eprintln!(
            "{items} items, {label}: median {:.1} ms, samples {:?}",
            sorted[2],
            times
                .iter()
                .map(|t| (t * 10.0).round() / 10.0)
                .collect::<Vec<_>>()
        );
    };
    sample("keyset page (switch on, marker present)");
    {
        let kernel = open();
        sink(
            &kernel,
            "urn:iki:store:update",
            &[
                (
                    "content",
                    &format!(
                        "DELETE WHERE {{ GRAPH <{G}> {{ ?s <{}> ?o }} }}",
                        order::VALID
                    ),
                ),
                ("graph", G),
            ],
        );
        assert!(!marker_present(&kernel));
    }
    sample("main's listing (the fallback, marker removed)");
}
