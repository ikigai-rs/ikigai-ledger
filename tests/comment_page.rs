//! **One item's comments, a page at a time** (ledger #5496).
//!
//! An item's comments could only be read all together: `item:{id}` took no argument about
//! them, and `items` and `next` took `comments=all|last|none`, never a page. An operator brought
//! in items with 7 to 8 MB of comments each, and a client that bounds its reads (2 MiB) could
//! not open one at all. `comment` now answers Source: a page of one item's comments, newest
//! first, in the reverse of the item's own order, bounded by `limit` and `max-bytes`, with
//! `before` for the next page. `item:{id}` takes `comments=` as `items` does.
//!
//! Each test here failed before the change: `comment` answered only Sink, and `item:{id}`
//! ignored `comments=`.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use common::*;
use ikigai_core::{Capability, Error, Iri, Kernel, Request, TraceEvent, Tracer, Verb};

const PAGE: &str = "urn:iki:ledger:comment";
const MIB: usize = 1024 * 1024;

fn json(kernel: &Kernel, iri: &str, args: &[(&str, &str)]) -> (serde_json::Value, usize) {
    let mut all = vec![("as", "application/json")];
    all.extend_from_slice(args);
    let text = source(kernel, iri, &all);
    let size = text.len();
    (
        serde_json::from_str(&text).expect("the JSON face parses"),
        size,
    )
}

fn ids(doc: &serde_json::Value) -> Vec<String> {
    doc.as_array()
        .expect("a list of comments")
        .iter()
        .map(|c| c["id"].as_str().expect("an id").to_string())
        .collect()
}

/// Every comment on `item`, as the item's own JSON lists them.
fn item_order(kernel: &Kernel, item: &str) -> Vec<String> {
    let (doc, _) = json(kernel, &format!("urn:iki:ledger:item:{item}"), &[]);
    ids(&doc["item"]["comments"])
}

/// Read every page of `item`'s comments, calling `between` after each page, and hand back the
/// ids in the order the pages gave them, and each answer's size.
fn read_all_pages(
    kernel: &Kernel,
    item: &str,
    extra: &[(&str, &str)],
    mut between: impl FnMut(usize),
) -> (Vec<String>, Vec<usize>) {
    let mut seen = Vec::new();
    let mut sizes = Vec::new();
    let mut before: Option<String> = None;
    for page in 0.. {
        let mut args = vec![("item", item)];
        args.extend_from_slice(extra);
        if let Some(before) = &before {
            args.push(("before", before));
        }
        let (doc, size) = json(kernel, PAGE, &args);
        sizes.push(size);
        assert_eq!(doc["schema"], 1);
        assert_eq!(doc["ledger"], "default");
        let got = ids(&doc["comments"]);
        assert!(!got.is_empty(), "page {page} holds at least one comment");
        seen.extend(got);
        between(page);
        match doc["next"].as_str() {
            Some(next) => {
                assert_eq!(Some(next), seen.last().map(String::as_str));
                before = Some(next.to_string());
            }
            None => break,
        }
        assert!(page < 1_000, "paging does not end");
    }
    (seen, sizes)
}

/// ★ The report: an item with 8 MB of comments is read whole by pages, every answer under the
/// T3 adapter's 2 MiB, newest first, none missing or repeated, also with a comment written
/// halfway through.
#[test]
fn an_item_with_eight_megabytes_of_comments_reads_by_pages_under_two_mebibytes() {
    let kernel = kernel();
    append(&kernel, "An imported item with a long history", &[]);
    // 128 comments of 64 KiB: 8 MiB of text.
    for n in 0..128 {
        let text = format!("comment {n:03} {}", "x".repeat(64 * 1024 - 12));
        sink(&kernel, PAGE, &[("item", "#1"), ("content", &text)]);
    }
    let order = item_order(&kernel, "1");
    assert_eq!(order.len(), 128);
    let newest_first: Vec<String> = order.iter().rev().cloned().collect();

    let (seen, sizes) = read_all_pages(&kernel, "#1", &[], |_| {});
    assert_eq!(seen, newest_first, "every comment, newest first, once");
    assert!(sizes.iter().all(|s| *s < 2 * MIB), "page sizes {sizes:?}");
    assert!(sizes.len() > 4, "8 MiB took {} pages", sizes.len());

    // A comment written while somebody pages: it is newer than every page already read, so it
    // never shows up in an older one, and no older comment repeats or is skipped.
    let mut written = false;
    let (seen, sizes) = read_all_pages(&kernel, "#1", &[], |page| {
        if page == 3 {
            sink(
                &kernel,
                PAGE,
                &[("item", "#1"), ("content", "written while somebody paged")],
            );
            written = true;
        }
    });
    assert!(written);
    assert_eq!(seen, newest_first, "the pages after the write");
    assert!(sizes.iter().all(|s| *s < 2 * MIB), "page sizes {sizes:?}");
    // And the next reader sees it first.
    let (doc, _) = json(&kernel, PAGE, &[("item", "#1"), ("limit", "1")]);
    assert_eq!(doc["total"], 129);
    assert_eq!(doc["comments"][0]["text"], "written while somebody paged");
}

/// `limit` and `max-bytes` both bound a page, `max-bytes` never below one comment, and a page's
/// comment is exactly what the item's own JSON writes for it.
#[test]
fn a_page_is_bounded_by_limit_and_bytes_and_its_comments_are_the_items_own() {
    let kernel = kernel();
    append(&kernel, "Short and long", &[]);
    for n in 0..7 {
        sink(
            &kernel,
            PAGE,
            &[
                ("item", "1"),
                ("content", &format!("c{n} {}", "y".repeat(100))),
            ],
        );
    }
    let (item, _) = json(&kernel, "urn:iki:ledger:item:1", &[]);
    let all = item["item"]["comments"].as_array().unwrap().clone();

    let (page, _) = json(&kernel, PAGE, &[("item", "#1"), ("limit", "3")]);
    assert_eq!(page["total"], 7);
    assert_eq!(page["item"], item["item"]["iri"]);
    let expected: Vec<serde_json::Value> = all.iter().rev().take(3).cloned().collect();
    assert_eq!(page["comments"].as_array().unwrap(), &expected);
    assert_eq!(page["next"], expected[2]["id"]);

    // A comment costs the bytes its JSON takes and a comma: max-bytes of two comments and
    // most of a third holds two, not three; 1 byte still holds one.
    let cost = |c: &serde_json::Value| serde_json::to_string(c).unwrap().len() + 1;
    let two = cost(&expected[0]) + cost(&expected[1]) + cost(&expected[2]) - 1;
    let (page, _) = json(
        &kernel,
        PAGE,
        &[("item", "1"), ("max-bytes", &two.to_string())],
    );
    assert_eq!(ids(&page["comments"]).len(), 2);
    let (page, _) = json(&kernel, PAGE, &[("item", "1"), ("max-bytes", "1")]);
    assert_eq!(ids(&page["comments"]).len(), 1);
    assert_eq!(page["next"], page["comments"][0]["id"]);

    // The whole set in one page ends with null.
    let (page, _) = json(&kernel, PAGE, &[("item", "1"), ("limit", "250")]);
    assert_eq!(ids(&page["comments"]).len(), 7);
    assert!(page["next"].is_null());

    // Every spelling the Sink takes.
    let iri = item["item"]["iri"].as_str().unwrap().to_string();
    for spelling in ["1", "#1", iri.as_str()] {
        let (page, _) = json(&kernel, PAGE, &[("item", spelling), ("limit", "1")]);
        assert_eq!(page["total"], 7, "item={spelling}");
    }
}

/// Comments in one millisecond come back in exactly the reverse of the item's order: the one
/// order, ties included.
#[test]
fn ties_fall_in_the_reverse_of_the_items_order() {
    use ikigai_core::{Clock, Fallback, Space, Time};
    use ikigai_store::DurableStore;
    struct Frozen;
    impl Clock for Frozen {
        fn now(&self) -> Time {
            Time::from_millis(1_789_430_400_000)
        }
    }
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(Frozen));
    append(&kernel, "All at once", &[]);
    for n in 0..20 {
        sink(
            &kernel,
            PAGE,
            &[("item", "1"), ("content", &format!("tied {n:02}"))],
        );
    }
    let newest_first: Vec<String> = item_order(&kernel, "1").into_iter().rev().collect();
    let (seen, _) = read_all_pages(&kernel, "1", &[("limit", "3")], |_| {});
    assert_eq!(seen, newest_first);
}

#[test]
fn a_before_of_another_item_or_of_nothing_is_refused() {
    let kernel = kernel();
    append(&kernel, "One", &[]);
    append(&kernel, "Two", &[]);
    sink(&kernel, PAGE, &[("item", "1"), ("content", "on one")]);
    sink(&kernel, PAGE, &[("item", "2"), ("content", "on two")]);
    let on_two = item_order(&kernel, "2").remove(0);
    for before in [
        on_two.as_str(),
        "urn:iki:ledger:comment:nothing",
        "not an iri",
    ] {
        let error = try_verb(
            &kernel,
            Verb::Source,
            PAGE,
            &[("item", "1"), ("before", before)],
        )
        .expect_err("refused");
        assert!(
            matches!(&error, Error::InvalidArgument { name, .. } if name == "before"),
            "before={before}: {error}"
        );
    }
    for limit in ["0", "251", "ten"] {
        let error = try_verb(
            &kernel,
            Verb::Source,
            PAGE,
            &[("item", "1"), ("limit", limit)],
        )
        .expect_err("refused");
        assert!(
            matches!(&error, Error::InvalidArgument { name, .. } if name == "limit"),
            "limit={limit}: {error}"
        );
    }
    for bytes in ["0", "-1", "lots", "16777217"] {
        let error = try_verb(
            &kernel,
            Verb::Source,
            PAGE,
            &[("item", "1"), ("max-bytes", bytes)],
        )
        .expect_err("refused");
        assert!(
            matches!(&error, Error::InvalidArgument { name, .. } if name == "max-bytes"),
            "max-bytes={bytes}: {error}"
        );
    }
}

/// The plain face says the count, the order and where the next page is in words; Turtle is the
/// page's comments.
#[test]
fn the_plain_and_turtle_faces() {
    let kernel = kernel();
    append(&kernel, "Faces", &[]);
    let (empty, _) = (source(&kernel, PAGE, &[("item", "1")]), ());
    assert_eq!(empty, "#1: no comments (0 comments in all)\n");
    for n in 0..3 {
        sink(
            &kernel,
            PAGE,
            &[("item", "1"), ("content", &format!("said {n}"))],
        );
    }
    let first = source(&kernel, PAGE, &[("item", "1"), ("limit", "2")]);
    assert!(
        first.starts_with("#1: 2 of 3 comments, newest first:\n"),
        "{first}"
    );
    assert!(first.find("said 2").unwrap() < first.find("said 1").unwrap());
    assert!(!first.contains("said 0"));
    let next = item_order(&kernel, "1")[1].clone();
    assert!(
        first.ends_with(&format!(
            "\nolder comments remain: read the next page with before={next}\n"
        )),
        "{first}"
    );
    let last = source(&kernel, PAGE, &[("item", "1"), ("before", &next)]);
    assert!(
        last.starts_with(&format!(
            "#1: 1 of 3 comments older than {next}, newest first:\n"
        )),
        "{last}"
    );
    assert!(last.contains("said 0") && last.ends_with("\nno older comments\n"));

    let turtle = source(
        &kernel,
        PAGE,
        &[("item", "1"), ("limit", "2"), ("as", "text/turtle")],
    );
    assert!(turtle.contains("said 2") && turtle.contains("said 1"));
    assert!(!turtle.contains("said 0"), "{turtle}");
}

/// ★ A page of a 5,000-comment item does not get slower in proportion to the text it leaves
/// out: the page is chosen by its keys, and only its own comments' text is read. Timings are
/// printed (`--nocapture`), not asserted; the assertion is on the answer.
#[test]
fn a_page_of_five_thousand_comments_costs_its_own_text_not_the_items() {
    const COMMENTS: usize = 5_000;
    const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
    const DC: &str = "http://purl.org/dc/terms/";
    const XSD_DATETIME: &str = "http://www.w3.org/2001/XMLSchema#dateTime";
    let kernel = kernel();
    let mut timings = Vec::new();
    for (number, text_size) in [(1, 16), (2, 2_048)] {
        let item = append_iri(
            &kernel,
            &format!("{COMMENTS} comments of {text_size} bytes"),
            &[],
        );
        let filler = "z".repeat(text_size);
        let per_update = 300_000 / (text_size + 300);
        let mut first = 0;
        while first < COMMENTS {
            let last = (first + per_update).min(COMMENTS);
            let mut data = String::new();
            for k in first..last {
                let at = format!(
                    "\"2020-02-01T{:02}:{:02}:{:02}Z\"^^<{XSD_DATETIME}>",
                    k / 3600,
                    (k / 60) % 60,
                    k % 60
                );
                data.push_str(&format!(
                    "<urn:iki:ledger:comment:bulk{number}x{k:06}> a <{NS}Comment> ; \
                     <{NS}onItem> <{item}> ; <{NS}body> \"{k:06} {filler}\" ; \
                     <{DC}created> {at} ; <{NS}itemRevision> {rev} .\n",
                    rev = k + 10
                ));
            }
            sink(
                &kernel,
                "urn:iki:store:graph-update",
                &[
                    ("graph", "urn:iki:ledger:graph:default"),
                    (
                        "content",
                        &format!(
                            "INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ {data} }} }}"
                        ),
                    ),
                ],
            );
            first = last;
        }
        let id = number.to_string();
        // Warm once, then time a first page and a page from the middle, each a fresh read
        // (`max-bytes` differs per run, so none is served from the cache).
        let middle = format!("urn:iki:ledger:comment:bulk{number}x{:06}", COMMENTS / 2);
        let _ = json(&kernel, PAGE, &[("item", &id), ("max-bytes", "1048000")]);
        let mut first_page = Vec::new();
        let mut middle_page = Vec::new();
        for run in 0..3 {
            let bytes = (1_048_576 - run).to_string();
            let started = Instant::now();
            let (doc, _) = json(&kernel, PAGE, &[("item", &id), ("max-bytes", &bytes)]);
            first_page.push(started.elapsed());
            assert_eq!(doc["total"], COMMENTS);
            assert_eq!(ids(&doc["comments"]).len(), 50);
            assert_eq!(
                doc["comments"][0]["id"],
                format!("urn:iki:ledger:comment:bulk{number}x{:06}", COMMENTS - 1)
            );
            let started = Instant::now();
            let (doc, _) = json(
                &kernel,
                PAGE,
                &[("item", &id), ("before", &middle), ("max-bytes", &bytes)],
            );
            middle_page.push(started.elapsed());
            assert_eq!(
                doc["comments"][0]["id"],
                format!(
                    "urn:iki:ledger:comment:bulk{number}x{:06}",
                    COMMENTS / 2 - 1
                )
            );
        }
        let started = Instant::now();
        let whole = source(&kernel, &format!("urn:iki:ledger:item:{id}"), &[]);
        let whole_time = started.elapsed();
        timings.push((
            text_size,
            COMMENTS * (text_size + 7),
            first_page.into_iter().min().unwrap(),
            middle_page.into_iter().min().unwrap(),
            whole_time,
            whole.len(),
        ));
    }
    for (text, total, first, middle, whole, whole_len) in &timings {
        eprintln!(
            "{COMMENTS} comments of {text} bytes ({total} bytes of text): first page {first:?}, \
             middle page {middle:?}; the whole item read {whole:?} ({whole_len} bytes)"
        );
    }
}

/// The read grant the README publishes for one ledger reads a page there, and is refused on
/// another ledger.
#[test]
fn the_published_read_grant_reads_a_page_on_its_ledger_only() {
    let kernel = kernel();
    for ledger in ["alpha", "beta"] {
        sink(
            &kernel,
            &format!("urn:iki:ledger:{ledger}:append"),
            &[("content", "Read me")],
        );
        sink(
            &kernel,
            &format!("urn:iki:ledger:{ledger}:comment"),
            &[("item", "1"), ("content", "a comment")],
        );
    }
    let reader = Capability::scoped(["urn:cap:ledger:read:alpha".to_string(), graph_read("alpha")]);
    let page = try_as(
        &kernel,
        &reader,
        Verb::Source,
        "urn:iki:ledger:alpha:comment",
        &[("item", "1"), ("as", "application/json")],
    )
    .expect("a page on alpha");
    assert!(page.contains("a comment"), "{page}");
    let refused = try_as(
        &kernel,
        &reader,
        Verb::Source,
        "urn:iki:ledger:beta:comment",
        &[("item", "1")],
    )
    .expect_err("refused on beta");
    assert!(
        matches!(refused, Error::Denied(_)),
        "refused as a denial: {refused}"
    );
    // The read grant writes nothing.
    try_as(
        &kernel,
        &reader,
        Verb::Sink,
        "urn:iki:ledger:alpha:comment",
        &[("item", "1"), ("content", "no")],
    )
    .expect_err("a read grant does not comment");
}

/// `decision` shares `comment`'s code and gains no Source.
#[test]
fn decision_does_not_answer_source() {
    let kernel = kernel();
    append(&kernel, "Decided", &[]);
    try_verb(
        &kernel,
        Verb::Source,
        "urn:iki:ledger:decision",
        &[("item", "1")],
    )
    .expect_err("decision answers no Source");
}

#[derive(Default)]
struct Trace(Mutex<Vec<TraceEvent>>);
impl Tracer for Trace {
    fn wants_dependencies(&self) -> bool {
        true
    }
    fn record(&self, event: TraceEvent) {
        self.0.lock().unwrap().push(event);
    }
}

/// The bytes and whether the read was a cache hit.
fn traced(kernel: &Kernel, args: &[(&str, &str)]) -> (Vec<u8>, bool) {
    let trace = Arc::new(Trace::default());
    let mut request = Request::new(Verb::Source, Iri::parse(PAGE).unwrap());
    for (name, value) in args {
        request = request.with_arg(
            *name,
            ikigai_core::ArgRef::Inline(value.as_bytes().to_vec()),
        );
    }
    let repr = futures::executor::block_on(kernel.issue_traced(
        request,
        &Capability::root(),
        trace.clone(),
    ))
    .unwrap();
    let events = trace.0.lock().unwrap();
    (repr.bytes, events.len() == 1 && events[0].cache_hit)
}

#[test]
fn a_cached_page_is_recomputed_after_a_new_comment() {
    let kernel = kernel();
    append(&kernel, "Cached", &[]);
    sink(&kernel, PAGE, &[("item", "1"), ("content", "first")]);
    for face in ["application/json", "text/plain", "text/turtle"] {
        let args = [("item", "1"), ("as", face)];
        let (before, _) = traced(&kernel, &args);
        let (again, hit) = traced(&kernel, &args);
        assert!(hit, "{face}: a second read is served from the cache");
        assert_eq!(again, before);
        sink(
            &kernel,
            PAGE,
            &[("item", "1"), ("content", &format!("after {face}"))],
        );
        let (after, hit) = traced(&kernel, &args);
        assert!(!hit, "{face}: recomputed after a new comment");
        assert!(
            String::from_utf8_lossy(&after).contains(&format!("after {face}")),
            "{face}: the new comment is on the page"
        );
    }
}

/// `comments=` on the item read, as `items` reads it.
#[test]
fn the_item_read_takes_comments_as_items_does() {
    let kernel = kernel();
    append(&kernel, "Shaped", &[]);
    for n in 0..3 {
        sink(
            &kernel,
            PAGE,
            &[("item", "1"), ("content", &format!("note {n}"))],
        );
    }
    let item = "urn:iki:ledger:item:1";
    let whole = source(&kernel, item, &[("as", "application/json")]);
    // Without the argument, and with its default, the same bytes.
    assert_eq!(
        source(
            &kernel,
            item,
            &[("as", "application/json"), ("comments", "all")]
        ),
        whole
    );
    assert_eq!(
        source(&kernel, item, &[("comments", "all")]),
        source(&kernel, item, &[])
    );

    let (last, _) = json(&kernel, item, &[("comments", "last")]);
    let last_ids = ids(&last["item"]["comments"]);
    assert_eq!(last_ids, vec![item_order(&kernel, "1")[2].clone()]);
    assert_eq!(last["item"]["omitted"], serde_json::json!(["comments"]));
    // `items` writes the same row.
    let (listing, _) = json(&kernel, "urn:iki:ledger:items", &[("comments", "last")]);
    assert_eq!(listing["items"][0]["comments"], last["item"]["comments"]);

    let (none, _) = json(&kernel, item, &[("comments", "none")]);
    assert!(ids(&none["item"]["comments"]).is_empty());

    // The refusals `items` makes.
    for (args, face) in [
        (vec![("comments", "last")], "plain"),
        (vec![("comments", "none"), ("as", "text/turtle")], "Turtle"),
        (
            vec![("comments", "some"), ("as", "application/json")],
            "JSON",
        ),
    ] {
        let error = try_verb(&kernel, Verb::Source, item, &args).expect_err("refused");
        assert!(
            matches!(&error, Error::InvalidArgument { name, .. } if name == "comments"),
            "{face}: {error}"
        );
    }
}

// ---------------------------------------------------------------- second round (ledger #5496)
//
// Data only a write that did not go through this ledger's Sink makes, which this crate
// supports (`tests/malformed_timestamps.rs`). Each of these failed before the page was cut in
// Rust: `LIMIT limit+1` counted rows, duplicates were removed after it, and the `before` FILTER
// stated the order a second time.

const LIVE: &str = "urn:iki:ledger:graph:default";
const LEDGER_NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const CREATED: &str = "http://purl.org/dc/terms/created";

/// Add a triple through the store's narrow door, as an out-of-band writer would.
fn add_by_hand(kernel: &Kernel, subject: &str, predicate: &str, object: &str) {
    sink(
        kernel,
        "urn:iki:store:graph-update",
        &[
            ("graph", LIVE),
            (
                "content",
                &format!(
                    "INSERT DATA {{ GRAPH <{LIVE}> {{ <{subject}> <{predicate}> {object} }} }}"
                ),
            ),
        ],
    );
}

/// Replace every value of `predicate` on `subject` (or remove them all).
fn replace_by_hand(kernel: &Kernel, subject: &str, predicate: &str, object: Option<&str>) {
    let insert = object
        .map(|o| format!("INSERT {{ GRAPH <{LIVE}> {{ <{subject}> <{predicate}> {o} }} }} "))
        .unwrap_or_default();
    sink(
        kernel,
        "urn:iki:store:graph-update",
        &[
            ("graph", LIVE),
            (
                "content",
                &format!(
                    "DELETE {{ GRAPH <{LIVE}> {{ <{subject}> <{predicate}> ?o }} }} {insert}\
                     WHERE {{ GRAPH <{LIVE}> {{ <{subject}> <{predicate}> ?o }} }}"
                ),
            ),
        ],
    );
}

fn with_comments(kernel: &Kernel, count: usize) {
    append(kernel, "Hand-edited history", &[]);
    for n in 0..count {
        sink(
            kernel,
            PAGE,
            &[("item", "1"), ("content", &format!("comment {n:03}"))],
        );
    }
}

/// Read every page, asserting they give exactly the item's own comments, newest first, each
/// once, and that every page but none is empty.
fn pages_are_the_items_order(kernel: &Kernel, extra: &[(&str, &str)]) {
    let newest_first: Vec<String> = item_order(kernel, "1").into_iter().rev().collect();
    let (seen, _) = read_all_pages(kernel, "1", extra, |_| {});
    assert_eq!(seen, newest_first, "every page, with {extra:?}");
    let (first, _) = json(kernel, PAGE, &[("item", "1")]);
    assert_eq!(
        first["total"].as_u64(),
        Some(newest_first.len() as u64),
        "total agrees with the pages"
    );
}

#[test]
fn a_comment_with_two_bodies_does_not_end_the_page_early() {
    let kernel = kernel();
    with_comments(&kernel, 120);
    let order = item_order(&kernel, "1");
    add_by_hand(
        &kernel,
        &order[100],
        &format!("{LEDGER_NS}body"),
        "\"a second body\"",
    );
    let (page, _) = json(&kernel, PAGE, &[("item", "1")]);
    assert_eq!(ids(&page["comments"]).len(), 50);
    assert!(
        !page["next"].is_null(),
        "70 older comments remain: {}",
        page["next"]
    );
    pages_are_the_items_order(&kernel, &[]);
    pages_are_the_items_order(&kernel, &[("limit", "1")]);
}

#[test]
fn a_comment_with_two_created_values_does_not_end_the_page_early() {
    let kernel = kernel();
    with_comments(&kernel, 120);
    let order = item_order(&kernel, "1");
    add_by_hand(
        &kernel,
        &order[100],
        CREATED,
        "\"2026-09-15T00:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime>",
    );
    let (page, _) = json(&kernel, PAGE, &[("item", "1")]);
    assert!(!page["next"].is_null(), "older comments remain: {page}");
    pages_are_the_items_order(&kernel, &[]);
    pages_are_the_items_order(&kernel, &[("limit", "1")]);
}

#[test]
fn a_comment_with_two_revisions_ends_its_paging() {
    let kernel = kernel();
    with_comments(&kernel, 3);
    let order = item_order(&kernel, "1");
    add_by_hand(
        &kernel,
        &order[1],
        &format!("{LEDGER_NS}itemRevision"),
        "\"900\"^^<http://www.w3.org/2001/XMLSchema#integer>",
    );
    // The item's own read lists it once, at its first place; it listed it twice.
    assert_eq!(item_order(&kernel, "1"), order);
    pages_are_the_items_order(&kernel, &[("limit", "1")]);
}

#[test]
fn a_comment_whose_created_cannot_be_read_never_empties_a_page() {
    let kernel = kernel();
    with_comments(&kernel, 4);
    let order = item_order(&kernel, "1");
    replace_by_hand(&kernel, &order[1], CREATED, Some("\"yesterday\""));
    // The item's own read leaves it out, and so does every page, and `total`.
    assert_eq!(item_order(&kernel, "1").len(), 3);
    pages_are_the_items_order(&kernel, &[("limit", "1")]);
}

#[test]
fn a_legacy_comment_with_a_local_time_is_not_skipped() {
    let kernel = kernel();
    with_comments(&kernel, 3);
    let order = item_order(&kernel, "1");
    // Two comments from before revisions, one with a `created` with no timezone, within 14
    // hours of the other's: SPARQL cannot say which is older, so a FILTER that compares them
    // is false both ways.
    for at in [&order[0], &order[1]] {
        replace_by_hand(&kernel, at, &format!("{LEDGER_NS}itemRevision"), None);
    }
    replace_by_hand(
        &kernel,
        &order[0],
        CREATED,
        Some("\"2026-09-14T03:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime>"),
    );
    replace_by_hand(
        &kernel,
        &order[1],
        CREATED,
        Some("\"2026-09-14T00:00:00\"^^<http://www.w3.org/2001/XMLSchema#dateTime>"),
    );
    assert_eq!(item_order(&kernel, "1").len(), 3);
    pages_are_the_items_order(&kernel, &[("limit", "1")]);
}

/// Write ten checkpoints on `item` at each of `epochs` fresh claim epochs, with nine fields of
/// about `status_bytes` each (a field holds at most 500 characters).
fn checkpoints_on(kernel: &Kernel, item: &str, epochs: usize, status_bytes: usize) {
    for epoch in 0..epochs {
        let said = sink(
            kernel,
            "urn:iki:ledger:claim",
            &[("item", item), ("content", "worker-1"), ("lease", "30m")],
        );
        let epoch_number = said
            .split("epoch ")
            .nth(1)
            .and_then(|t| t.split(|c: char| !c.is_ascii_digit()).next())
            .unwrap_or_else(|| panic!("an epoch in {said}"))
            .to_string();
        // Ten checkpoints is the most one epoch takes; each supersedes the one before.
        for n in 0..10 {
            let body = serde_json::json!({
                "by": "agent",
                "status": format!("epoch {epoch} checkpoint {n} {}", "s".repeat(status_bytes)),
                "next": "Go on.",
                "work": "none",
                "done": (0..4).map(|d| format!("done {d} {}", "d".repeat(190))).collect::<Vec<_>>(),
                "open": (0..4).map(|d| format!("open {d} {}", "o".repeat(290))).collect::<Vec<_>>(),
                "findings": [{"text": "A finding.", "verified": false}],
            })
            .to_string();
            sink(
                kernel,
                "urn:iki:ledger:checkpoint",
                &[("item", item), ("epoch", &epoch_number), ("content", &body)],
            );
        }
        ok(
            kernel,
            Verb::Delete,
            "urn:iki:ledger:claim",
            &[("item", item), ("content", "letting go")],
        );
    }
}

/// ★ Checkpoints are read for a page's comments only (ledger #5496): a page of 50 small
/// comments on an item with 200 checkpoints it leaves out costs about what it costs with none.
/// Timings are printed (`--nocapture`), not asserted. And a page's checkpoint, superseded or
/// not, is byte for byte the item's, though the checkpoint that supersedes it is on another
/// page.
#[test]
fn a_page_reads_the_checkpoints_of_its_own_comments_only() {
    let kernel = kernel();
    append(&kernel, "No checkpoints", &[]);
    append(&kernel, "Two hundred checkpoints", &[]);
    checkpoints_on(&kernel, "2", 20, 450);
    for item in ["1", "2"] {
        for n in 0..50 {
            sink(
                &kernel,
                PAGE,
                &[("item", item), ("content", &format!("small {n}"))],
            );
        }
    }
    let mut timings = Vec::new();
    for item in ["1", "2"] {
        let mut best = std::time::Duration::MAX;
        for _ in 0..5 {
            // A different `limit` a read, so no read is served from the cache.
            let started = Instant::now();
            let (page, _) = json(&kernel, PAGE, &[("item", item), ("limit", "50")]);
            best = best.min(started.elapsed());
            assert_eq!(ids(&page["comments"]).len(), 50);
            sink(
                &kernel,
                PAGE,
                &[("item", item), ("content", "bust the cache")],
            );
        }
        timings.push((item, best));
    }
    eprintln!("a page of 50 small comments, best of 5: {timings:?} (item 1: no checkpoints; item 2: 200 left out)");

    // Every page of item 2 in threes: each comment is the item's own, checkpoints included,
    // and a superseded one says so though its successor is on the page before.
    let (whole, _) = json(&kernel, "urn:iki:ledger:item:2", &[]);
    let expected: Vec<serde_json::Value> = whole["item"]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .cloned()
        .collect();
    let mut got = Vec::new();
    let mut before: Option<String> = None;
    loop {
        let mut args = vec![("item", "2"), ("limit", "3")];
        if let Some(before) = &before {
            args.push(("before", before));
        }
        let (page, _) = json(&kernel, PAGE, &args);
        got.extend(page["comments"].as_array().unwrap().iter().cloned());
        match page["next"].as_str() {
            Some(next) => before = Some(next.to_string()),
            None => break,
        }
    }
    assert_eq!(got.len(), expected.len());
    let superseded = got
        .iter()
        .filter(|c| !c["checkpoint"]["superseded_at"].is_null())
        .count();
    assert_eq!(
        superseded, 199,
        "every checkpoint but the last is superseded"
    );
    assert_eq!(got, expected);
}

/// What a JSON page holds besides its comments: `schema`, `ledger`, `item`, `total`, the
/// brackets and `next`, two IRIs at most. Generous on purpose: it is a bound, not a size.
const ENVELOPE: usize = 512;

/// Read every page with `extra` and check each JSON answer is within `max_bytes` and the
/// envelope, unless it is one comment alone; hand back the pages' sizes.
fn every_page_within(kernel: &Kernel, item: &str, max_bytes: usize) -> Vec<usize> {
    let bytes = max_bytes.to_string();
    let extra = [("max-bytes", bytes.as_str())];
    let mut before: Option<String> = None;
    let mut sizes = Vec::new();
    let mut seen = 0;
    loop {
        let mut args = vec![("item", item)];
        args.extend_from_slice(&extra);
        if let Some(before) = &before {
            args.push(("before", before));
        }
        let (page, size) = json(kernel, PAGE, &args);
        let held = ids(&page["comments"]).len();
        seen += held;
        assert!(
            size <= max_bytes + ENVELOPE || held == 1,
            "a page of {held} comments answered {size} bytes for max-bytes={max_bytes}"
        );
        sizes.push(size);
        match page["next"].as_str() {
            Some(next) => before = Some(next.to_string()),
            None => break,
        }
    }
    assert_eq!(seen, item_order(kernel, item).len());
    sizes
}

/// ★ `max-bytes` bounds the JSON answer (ledger #5496): each comment is counted as the JSON
/// writes it, every field included. It counted the text before encoding, so quotes (each
/// written as two bytes), a long `author` and checkpoints all passed it.
#[test]
fn max_bytes_bounds_the_json_answer() {
    let kernel = kernel();
    // Quotes: 400 KB of them is 800 KB of JSON, so two are past the default 1 MiB.
    append(&kernel, "Quotes", &[]);
    for _ in 0..3 {
        sink(
            &kernel,
            PAGE,
            &[("item", "1"), ("content", &"\"".repeat(400_000))],
        );
    }
    let sizes = every_page_within(&kernel, "1", 1_048_576);
    assert_eq!(sizes.len(), 3, "one comment a page: {sizes:?}");

    // A long author on short comments.
    append(&kernel, "Authors", &[]);
    let author = "a".repeat(100_000);
    for n in 0..20 {
        sink(
            &kernel,
            PAGE,
            &[
                ("item", "2"),
                ("content", &format!("short {n}")),
                ("author", &author),
            ],
        );
    }
    let sizes = every_page_within(&kernel, "2", 1_048_576);
    assert!(sizes.len() >= 2, "{sizes:?}");

    // Checkpoints: their fields count too.
    append(&kernel, "Checkpoints", &[]);
    checkpoints_on(&kernel, "3", 3, 450);
    let sizes = every_page_within(&kernel, "3", 20_000);
    assert!(sizes.len() > 1, "{sizes:?}");

    // One comment larger than max-bytes comes whole, alone on its page.
    let (page, size) = json(&kernel, PAGE, &[("item", "1"), ("max-bytes", "10")]);
    assert_eq!(ids(&page["comments"]).len(), 1);
    assert!(size > 800_000);
}

/// Every refusal says nothing was read, `limit=ten` included; an empty `before=` is refused,
/// not read as absent.
#[test]
fn every_refusal_says_nothing_was_read() {
    let kernel = kernel();
    append(&kernel, "Refused", &[]);
    sink(&kernel, PAGE, &[("item", "1"), ("content", "one")]);
    for (name, value) in [
        ("limit", "ten"),
        ("limit", "0"),
        ("limit", "251"),
        ("limit", ""),
        ("max-bytes", "lots"),
        ("max-bytes", "0"),
        ("max-bytes", "16777217"),
        ("before", ""),
        ("before", "  "),
        ("before", "urn:iki:ledger:comment:nothing"),
    ] {
        let error = try_verb(&kernel, Verb::Source, PAGE, &[("item", "1"), (name, value)])
            .expect_err("refused");
        match &error {
            Error::InvalidArgument { name: said, detail } => {
                assert_eq!(said, name, "{name}={value:?}: {error}");
                assert!(
                    detail.ends_with(". Nothing was read"),
                    "{name}={value:?}: {detail}"
                );
            }
            other => panic!("{name}={value:?}: {other:?}"),
        }
    }
}

/// Runs an armed request, once, just before the first store read whose query holds `marker`.
struct BeforeRead {
    inner: Arc<dyn ikigai_core::Space>,
    kernel: Arc<std::sync::OnceLock<Kernel>>,
    armed: Arc<Mutex<Option<(String, Request)>>>,
}

struct ReadGate {
    inner: Arc<dyn ikigai_core::Endpoint>,
    kernel: Arc<std::sync::OnceLock<Kernel>>,
    armed: Arc<Mutex<Option<(String, Request)>>>,
}

impl ikigai_core::Space for BeforeRead {
    fn resolve(&self, request: &Request, scope: &ikigai_core::Scope) -> ikigai_core::Resolution {
        let (kernel, armed) = (Arc::clone(&self.kernel), Arc::clone(&self.armed));
        self.inner
            .resolve(request, scope)
            .map_endpoint(move |inner| {
                Arc::new(ReadGate {
                    inner,
                    kernel,
                    armed,
                }) as Arc<dyn ikigai_core::Endpoint>
            })
    }
}

#[async_trait::async_trait]
impl ikigai_core::Endpoint for ReadGate {
    async fn invoke(
        &self,
        inv: &ikigai_core::Invocation<'_>,
    ) -> ikigai_core::Result<ikigai_core::Representation> {
        if inv.request.target.as_str() == "urn:iki:store:graph-select" {
            let query = inv.inline_str("query").unwrap_or_default().to_string();
            let fire = {
                let mut armed = self.armed.lock().unwrap();
                match armed.as_ref() {
                    Some((marker, _)) if query.contains(marker.as_str()) => armed.take(),
                    _ => None,
                }
            };
            if let Some((_, request)) = fire {
                let kernel = self.kernel.get().expect("the kernel is set");
                kernel.issue(request, &Capability::root()).await?;
            }
        }
        self.inner.invoke(inv).await
    }

    fn name(&self) -> &str {
        self.inner.name()
    }

    fn describe(&self) -> ikigai_core::Description {
        self.inner.describe()
    }
}

/// ★ An item deleted between two of a page's reads is refused as not found, never answered as
/// an empty page: before the keys are read, and between the keys and the fields.
#[test]
fn an_item_deleted_while_its_page_is_read_is_not_found() {
    use ikigai_core::{Fallback, Space};
    use ikigai_store::DurableStore;
    for marker in [
        "?comment ?created ?itemRevision",
        "VALUES ?comment",
        "?authorSource ?committer",
    ] {
        let cell = Arc::new(std::sync::OnceLock::new());
        let armed = Arc::new(Mutex::new(None));
        let store =
            Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>;
        let space = Fallback::new(vec![
            Arc::new(BeforeRead {
                inner: store,
                kernel: Arc::clone(&cell),
                armed: Arc::clone(&armed),
            }) as Arc<dyn Space>,
            Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
        ]);
        let kernel =
            Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
                .with_clock(Arc::new(TickingClock::default()));
        assert!(cell.set(kernel).is_ok());
        let kernel = cell.get().unwrap();
        append(kernel, "Deleted halfway", &[]);
        for n in 0..3 {
            sink(
                kernel,
                PAGE,
                &[("item", "1"), ("content", &format!("c{n}"))],
            );
        }
        *armed.lock().unwrap() = Some((
            marker.to_string(),
            Request::new(Verb::Delete, Iri::parse("urn:iki:ledger:item:1").unwrap()),
        ));
        let result = try_verb(
            kernel,
            Verb::Source,
            PAGE,
            &[("item", "1"), ("as", "application/json")],
        );
        assert!(armed.lock().unwrap().is_none(), "{marker}: the delete ran");
        assert!(
            matches!(&result, Err(Error::NotFound(_))),
            "deleted before the read of {marker:?}: {result:?}"
        );
    }
}

// ── Third round (ledger #5496): large comments, the store's answer bound, the contract ──────

/// The published read grant on `default`: a caller the store bounds, unlike root.
fn reader() -> Capability {
    Capability::scoped([
        "urn:cap:ledger:read:default".to_string(),
        graph_read("default"),
    ])
}

/// Read every page of item 1 and hand back the texts' leading numbers, newest first.
fn numbers_of_all_pages(kernel: &Kernel, extra: &[(&str, &str)]) -> Vec<usize> {
    let mut numbers = Vec::new();
    let mut before: Option<String> = None;
    for page in 0.. {
        let mut args = vec![("item", "1")];
        args.extend_from_slice(extra);
        if let Some(before) = &before {
            args.push(("before", before));
        }
        args.push(("as", "application/json"));
        let text = try_as(kernel, &reader(), Verb::Source, PAGE, &args)
            .unwrap_or_else(|e| panic!("page {page} with {extra:?}: {e}"));
        let doc: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        let comments = doc["comments"].as_array().expect("comments");
        assert!(
            !comments.is_empty(),
            "page {page} holds at least one comment"
        );
        for comment in comments {
            let text = comment["text"].as_str().expect("a text");
            numbers.push(text[..2].parse::<usize>().expect("a leading number"));
        }
        match doc["next"].as_str() {
            Some(next) => before = Some(next.to_string()),
            None => break,
        }
        assert!(page < 100, "paging does not end");
    }
    numbers
}

/// ★ Twenty comments of 900 KB are 18 MB, past the store's 16 MiB answer: the page used to
/// load every one of them in one SELECT and was refused, naming `query`. A page now reads the
/// lengths first and loads only what can fill it.
#[test]
fn twenty_comments_of_nine_hundred_kilobytes_read_by_pages() {
    let kernel = kernel();
    append(&kernel, "An item of large comments", &[]);
    for n in 0..20 {
        let text = format!("{n:02} {}", "y".repeat(900_000 - 3));
        sink(&kernel, PAGE, &[("item", "1"), ("content", &text)]);
    }
    let newest_first: Vec<usize> = (0..20).rev().collect();
    assert_eq!(numbers_of_all_pages(&kernel, &[]), newest_first, "default");
    assert_eq!(
        numbers_of_all_pages(&kernel, &[("limit", "250")]),
        newest_first,
        "limit=250"
    );
    // One comment over max-bytes comes whole and alone, as before.
    assert_eq!(
        numbers_of_all_pages(&kernel, &[("max-bytes", "1000")]),
        newest_first,
        "max-bytes=1000"
    );
}

/// A kernel over a store whose answers are bounded by `bytes`.
fn kernel_bounded(bytes: u64) -> Kernel {
    use ikigai_store::budget::{AnswerBound, AnswerBudget};
    kernel_over(
        ikigai_store::DurableStore::in_memory()
            .unwrap()
            .with_answer_budget(AnswerBudget::new(AnswerBound::new(100_000, bytes).unwrap())),
    )
}

/// A comment larger than the store's answer bound is refused by name, never as `query`.
#[test]
fn a_comment_past_the_stores_bound_is_refused_by_name() {
    // A host may bound answers below the 16 MiB default; a comment is at most 1 MiB of SPARQL.
    let kernel = kernel_bounded(512 * 1024);
    append(&kernel, "One very large comment", &[]);
    sink(
        &kernel,
        PAGE,
        &[("item", "1"), ("content", "small and newer")],
    );
    sink(
        &kernel,
        PAGE,
        &[("item", "1"), ("content", &"z".repeat(900_000))],
    );
    // The newest page holds the large one first; it alone cannot be read.
    let result = try_as(
        &kernel,
        &reader(),
        Verb::Source,
        PAGE,
        &[("item", "1"), ("as", "application/json")],
    );
    let Err(Error::InvalidArgument { name, detail }) = &result else {
        panic!("refused: {result:?}");
    };
    assert_ne!(name, "query", "{detail}");
    assert!(!detail.contains("query"), "{detail}");
    assert!(
        detail.contains("urn:iki:ledger:default:comment:"),
        "{detail}"
    );
    assert!(detail.contains("too large to read here"), "{detail}");
    assert!(detail.contains("Nothing was read"), "{detail}");
}

/// Past the ceiling, when the item's comment keys alone pass the store's bound, the refusal
/// is about the item, never `query`.
#[test]
fn an_item_past_the_ceiling_is_refused_as_the_item() {
    let kernel = kernel_bounded(64 * 1024);
    with_comments(&kernel, 400);
    let result = try_as(
        &kernel,
        &reader(),
        Verb::Source,
        PAGE,
        &[("item", "1"), ("as", "application/json")],
    );
    let Err(Error::InvalidArgument { name, detail }) = &result else {
        panic!("refused: {result:?}");
    };
    assert_eq!(name, "item", "{detail}");
    assert!(!detail.contains("query"), "{detail}");
    assert!(detail.contains("too many comments"), "{detail}");
    assert!(detail.contains("Nothing was read"), "{detail}");
}

/// The contract says what `max-bytes` counts: each comment as the JSON writes it.
#[test]
fn the_contract_says_max_bytes_counts_the_json() {
    use ikigai_core::{ActionSpec, Resolution, Scope, Space};
    let space = ikigai_ledger::space();
    let request = Request::new(Verb::Meta, Iri::parse(PAGE).unwrap());
    let Resolution::Hit(resolved) = space.resolve(&request, &Scope::empty()) else {
        panic!("comment resolves");
    };
    let actions: Vec<ActionSpec> = resolved.endpoint.describe().action_specs();
    let source = actions
        .iter()
        .find(|action| action.verb == Verb::Source)
        .expect("comment declares its source");
    let max_bytes = source
        .inputs
        .iter()
        .find(|arg| arg.name == "max-bytes")
        .expect("max-bytes is declared");
    assert!(
        !max_bytes.summary.contains("comment text"),
        "{}",
        max_bytes.summary
    );
    assert!(
        max_bytes
            .summary
            .contains("as the JSON writes it, all its fields included"),
        "{}",
        max_bytes.summary
    );
}

/// `as=text/html`'s refusal ends the list of faces and then says, in its own sentence, that
/// nothing was read.
#[test]
fn nothing_was_read_is_its_own_sentence() {
    let kernel = kernel();
    with_comments(&kernel, 1);
    let result = try_verb(
        &kernel,
        Verb::Source,
        PAGE,
        &[("item", "1"), ("as", "text/html")],
    );
    let Err(error) = &result else {
        panic!("refused: {result:?}");
    };
    let text = error.to_string();
    assert!(!text.contains(", and nothing was read"), "{text}");
    assert!(
        text.contains("application/json. Nothing was read"),
        "{text}"
    );
}

/// The ceiling, measured (ledger #5496): how many comments an item holds before the list of
/// its comment keys alone passes a store bound of 256 KiB, scaled to the default 16 MiB.
/// Run with `--ignored --nocapture`; it states a number and asserts none.
#[test]
#[ignore = "a measurement: run it by hand"]
fn measure_the_ceiling() {
    const BOUND: u64 = 256 * 1024;
    let kernel = kernel_bounded(BOUND);
    append(&kernel, "Many comments", &[]);
    let mut count = 0;
    loop {
        for _ in 0..25 {
            sink(&kernel, PAGE, &[("item", "1"), ("content", "c")]);
            count += 1;
        }
        let read = try_as(
            &kernel,
            &reader(),
            Verb::Source,
            PAGE,
            &[("item", "1"), ("limit", "1")],
        );
        if read.is_err() {
            let per = BOUND as f64 / count as f64;
            println!(
                "refused at {count} comments under {BOUND} bytes: about {per:.0} bytes a key, \
                 so about {:.0} comments under 16 MiB",
                (16 * 1024 * 1024) as f64 / per
            );
            break;
        }
        assert!(count < 20_000);
    }
}
