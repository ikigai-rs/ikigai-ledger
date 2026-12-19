//! **A condition reads a party in another ledger through the mirror** (ledger #5136, step 3 of
//! `docs/design/close-condition.md`, "Across ledgers").
//!
//! A child in the ledger `other` linked by a cross-ledger `parent` to `default#1` is seen in
//! `default` only through a `ledger:Mirror`. From 0.27.9 the mirror (`ledger:mirrorFormat 2`)
//! carries the child's standing close reason and evidence IRIs, and the close and ready
//! conditions read them. A mirror an older release wrote carries neither, and its party stays
//! missing in words that name the older mirror and the refresh. `ledger:mirrorVersion` keeps
//! its meaning: the subject's event count, and the compare-and-set.

mod common;

use std::sync::Arc;

use common::*;
use ikigai_core::{Capability, Fallback, Kernel, Space, Verb};
use ikigai_ledger::condition::shipped_evidence_kinds;
use ikigai_ledger::SpaceConfig;
use ikigai_store::DurableStore;
use serde_json::Value;

const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const RUN: &str = "https://github.com/acme/web/actions/runs/77";
const PULL: &str = "https://github.com/acme/web/pull/14";
const AWAY_TITLE: &str = "Move the remote pin";
const AWAY_BODY: &str = "Only readers of the ledger other may read this body";
const CHILD_RAN: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ; ledger:requires [
    rdfs:label "each child has a CI run" ;
    ledger:partyLink ledger:parent ; ledger:evidenceKind kind:github-actions-run ] ."#;

fn host() -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            SpaceConfig::default().evidence_kinds(shipped_evidence_kinds()),
        )) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
}

/// `default#1` governed, `other#1` its child by a cross-ledger `parent`, and the condition
/// declared for `when` (`close` or `ready`). Answers the child's IRI.
fn governed(kernel: &Kernel, when: &str) -> String {
    let item = append_iri(kernel, "Roll out the release", &[]);
    let receipt = sink(
        kernel,
        "urn:iki:ledger:other:append",
        &[("content", AWAY_TITLE), ("body", AWAY_BODY)],
    );
    let child = receipt.split_whitespace().nth(1).unwrap().to_string();
    sink(
        kernel,
        "urn:iki:ledger:other:link",
        &[("item", "1"), ("content", &item), ("type", "parent")],
    );
    sink(
        kernel,
        "urn:iki:ledger:item:1:condition",
        &[("when", when), ("content", CHILD_RAN)],
    );
    child
}

fn document(kernel: &Kernel, cap: Option<&Capability>) -> Value {
    let args = [("as", "application/json")];
    let text = match cap {
        Some(cap) => try_as(
            kernel,
            cap,
            Verb::Source,
            "urn:iki:ledger:item:1:condition",
            &args,
        )
        .unwrap(),
        None => source(kernel, "urn:iki:ledger:item:1:condition", &args),
    };
    serde_json::from_str(&text).unwrap()
}

/// The `why` of each missing row of the `when` condition, sorted.
fn whys(kernel: &Kernel, when: &str) -> Vec<String> {
    let mut whys: Vec<String> = document(kernel, None)[when]["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["why"].as_str().unwrap().to_string())
        .collect();
    whys.sort();
    whys
}

fn close_other(kernel: &Kernel, args: &[(&str, &str)]) {
    let mut all = vec![("item", "1")];
    all.extend_from_slice(args);
    sink(kernel, "urn:iki:ledger:other:close", &all);
}

fn reopen_other(kernel: &Kernel) {
    sink(kernel, "urn:iki:ledger:other:reopen", &[("item", "1")]);
}

/// The mirror's own triples in `default`'s graph, as `(predicate, object)`, sorted.
fn mirror(kernel: &Kernel) -> Vec<(String, String)> {
    let answer: Value = serde_json::from_str(&select(
        kernel,
        &format!(
            "SELECT ?p ?o WHERE {{ GRAPH <urn:iki:ledger:graph:default> {{ \
             ?m a <{NS}Mirror> ; ?p ?o }} }}"
        ),
    ))
    .unwrap();
    let mut rows: Vec<(String, String)> = answer["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["p"]["value"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches(NS)
                    .to_string(),
                b["o"]["value"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    rows.sort();
    rows
}

fn held(rows: &[(String, String)], predicate: &str) -> Vec<String> {
    rows.iter()
        .filter(|(p, _)| p == predicate)
        .map(|(_, o)| o.clone())
        .collect()
}

/// What the mirror in `default` names: its IRI, the item it is on, the link type and the
/// subject, and the version and openness it holds.
struct Held {
    mirror: String,
    target: String,
    link: String,
    subject: String,
    version: i64,
    open: bool,
}

fn held_mirror(kernel: &Kernel) -> Held {
    let rows = mirror(kernel);
    let one = |predicate: &str| held(&rows, predicate).remove(0);
    let answer: Value = serde_json::from_str(&select(
        kernel,
        &format!(
            "SELECT ?m WHERE {{ GRAPH <urn:iki:ledger:graph:default> {{ ?m a <{NS}Mirror> }} }}"
        ),
    ))
    .unwrap();
    Held {
        mirror: answer["results"]["bindings"][0]["m"]["value"]
            .as_str()
            .unwrap()
            .to_string(),
        target: one("onItem"),
        link: one("linkType"),
        subject: one("mirrorOf"),
        version: one("mirrorVersion").parse().unwrap(),
        open: one("subjectOpen") == "true",
    }
}

/// The triples every release from 0.17.0 to 0.27.8 wrote for a mirror (`write_mirror`'s
/// template, unchanged in those releases): eight predicates, with their literal datatypes.
fn older_template(m: &Held, open: bool, version: i64) -> String {
    format!(
        "<{mirror}> a <{NS}Mirror> ; <{NS}onItem> <{target}> ; <{NS}linkType> <{link}> ; \
         <{NS}mirrorOf> <{subject}> ; <{NS}subjectOpen> \"{open}\"^^xsd:boolean ; \
         <{NS}linkPresent> \"true\"^^xsd:boolean ; \
         <{NS}mirrorVersion> \"{version}\"^^xsd:integer ; \
         <{NS}committedAt> \"2026-01-01T00:00:00.000Z\"^^xsd:dateTime .",
        mirror = m.mirror,
        target = m.target,
        link = m.link,
        subject = m.subject,
    )
}

const XSD: &str = "PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> ";

/// Replace the mirror with one exactly as the 0.17.0 to 0.27.8 template writes it, by
/// `INSERT DATA`, keeping the version and openness it held.
fn as_an_older_release_wrote_it(kernel: &Kernel) {
    let m = held_mirror(kernel);
    sink(
        kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "DELETE WHERE {{ GRAPH <urn:iki:ledger:graph:default> {{ <{}> ?p ?o }} }}",
                m.mirror
            ),
        )],
    );
    sink(
        kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "{XSD}INSERT DATA {{ GRAPH <urn:iki:ledger:graph:default> {{ {} }} }}",
                older_template(&m, m.open, m.version)
            ),
        )],
    );
}

/// The update an older host runs for the subject's change: 0.27.8's `write_mirror`, verbatim
/// in its shape (replace everything, only while the held version is at most `version`).
fn older_write(kernel: &Kernel, m: &Held, open: bool, version: i64) {
    sink(
        kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "{XSD}WITH <urn:iki:ledger:graph:default> \
                 DELETE {{ <{mirror}> ?p ?o }} INSERT {{ {template} }} \
                 WHERE {{ <{target}> a <{NS}Item> . \
                   OPTIONAL {{ <{mirror}> <{NS}mirrorVersion> ?held }} \
                   FILTER(!BOUND(?held) || ?held <= {version}) \
                   OPTIONAL {{ <{mirror}> ?p ?o }} }}",
                mirror = m.mirror,
                target = m.target,
                template = older_template(m, open, version),
            ),
        )],
    );
}

fn met(kernel: &Kernel, when: &str) -> String {
    ok(
        kernel,
        Verb::Exists,
        &format!("urn:iki:ledger:item:1:condition:use:{when}:met"),
        &[],
    )
}

/// ★ Open, closed without evidence, closed not done, closed with it, reopened: the close
/// condition follows the child through its mirror, and the close of `default#1` with it.
#[test]
fn the_close_condition_follows_a_party_in_another_ledger_through_its_mirror() {
    let kernel = host();
    governed(&kernel, "close");
    assert_eq!(whys(&kernel, "close"), ["open"]);
    let refused = try_verb(
        &kernel,
        Verb::Sink,
        "urn:iki:ledger:close",
        &[("item", "1")],
    )
    .unwrap_err();
    assert!(format!("{refused:?}").contains("is open"), "{refused:?}");

    close_other(&kernel, &[]);
    assert_eq!(whys(&kernel, "close"), ["evidence missing"]);
    let face = source(&kernel, "urn:iki:ledger:item:1:condition", &[]);
    assert!(face.contains("closed done, but without a CI run"), "{face}");

    reopen_other(&kernel);
    close_other(&kernel, &[("reason", "wontfix"), ("evidence", RUN)]);
    assert_eq!(whys(&kernel, "close"), ["closed, not done"]);

    reopen_other(&kernel);
    assert_eq!(whys(&kernel, "close"), ["open"]);
    close_other(&kernel, &[("evidence", RUN)]);
    assert!(whys(&kernel, "close").is_empty());
    assert_eq!(met(&kernel, "close"), "true\n");

    // A reopen after the close stops it counting, and a close without evidence after that
    // does not bring the earlier evidence back: the mirror carries the standing close only.
    reopen_other(&kernel);
    assert_eq!(whys(&kernel, "close"), ["open"]);
    close_other(&kernel, &[("evidence", PULL)]);
    assert_eq!(whys(&kernel, "close"), ["evidence missing"]);
    close_other(&kernel, &[("evidence", RUN)]);
    assert!(whys(&kernel, "close").is_empty());

    let closed = sink(&kernel, "urn:iki:ledger:close", &[("item", "1")]);
    assert!(closed.starts_with("closed #1"), "{closed}");
}

/// The ready condition reads the same mirror: `next` holds `default#1` until the child closes
/// done with its run.
#[test]
fn the_ready_condition_follows_a_party_in_another_ledger_through_its_mirror() {
    let kernel = host();
    governed(&kernel, "ready");
    let next = |k: &Kernel| -> Value {
        serde_json::from_str(&source(
            k,
            "urn:iki:ledger:next",
            &[("as", "application/json")],
        ))
        .unwrap()
    };
    assert_eq!(next(&kernel)["ready"], 0);
    assert_eq!(whys(&kernel, "ready"), ["open"]);
    close_other(&kernel, &[]);
    assert_eq!(
        next(&kernel)["excluded"][0]["missing"]["why"],
        "evidence missing"
    );
    let plain = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(plain.contains("has not shown a CI run"), "{plain}");
    close_other(&kernel, &[("evidence", RUN)]);
    assert_eq!(next(&kernel)["ready"], 1);
    assert_eq!(met(&kernel, "ready"), "true\n");
    reopen_other(&kernel);
    assert_eq!(next(&kernel)["ready"], 0);

    as_an_older_release_wrote_it(&kernel);
    let plain = source(&kernel, "urn:iki:ledger:next", &[]);
    assert!(
        plain.contains(
            "is in the ledger other, and its mirror here was written by an older release, with \
             no close reason or evidence; link it again from other to refresh the mirror"
        ),
        "{plain}"
    );
}

/// ★ Brian's decision (option A): a reader with a grant on `default` and none on `other` sees
/// the child's close reason and evidence IRIs through the condition, and nothing else of it.
#[test]
fn a_reader_of_this_ledger_sees_the_close_reason_and_evidence_and_nothing_else() {
    let kernel = host();
    let child = governed(&kernel, "close");
    close_other(&kernel, &[("reason", "wontfix"), ("evidence", RUN)]);
    let reader = Capability::scoped(vec![
        "urn:cap:ledger:read:default".to_string(),
        graph_read("default"),
    ]);
    let plain = try_as(
        &kernel,
        &reader,
        Verb::Source,
        "urn:iki:ledger:item:1:condition",
        &[],
    )
    .unwrap();
    let json = document(&kernel, Some(&reader));
    let party = &json["close"]["requirements"][0]["parties"][0];
    assert_eq!(party["party"], child.as_str());
    assert_eq!(party["status"], "not-done");
    assert_eq!(party["by"][0], RUN);
    assert!(plain.contains("closed wontfix, not done"), "{plain}");
    for face in [plain, json.to_string()] {
        assert!(!face.contains(AWAY_TITLE), "{face}");
        assert!(!face.contains(AWAY_BODY), "{face}");
    }
    // And the graph itself holds no more of the child than the mirror's facts.
    let raw = select(
        &kernel,
        "SELECT ?s ?p ?o WHERE { GRAPH <urn:iki:ledger:graph:default> { ?s ?p ?o } }",
    );
    assert!(
        !raw.contains(AWAY_TITLE) && !raw.contains(AWAY_BODY),
        "{raw}"
    );
    // The child itself stays closed to this reader.
    assert!(try_as(&kernel, &reader, Verb::Source, &child, &[]).is_err());
}

/// The mirror's shape: format 2, the reason and evidence only while closed, `mirrorVersion`
/// still the subject's event count.
#[test]
fn the_mirror_carries_the_standing_close_only_while_closed() {
    let kernel = host();
    governed(&kernel, "close");
    let open = mirror(&kernel);
    assert_eq!(held(&open, "mirrorFormat"), ["2"]);
    assert!(held(&open, "subjectClosedReason").is_empty());
    assert!(held(&open, "subjectEvidence").is_empty());
    let version: i64 = held(&open, "mirrorVersion")[0].parse().unwrap();

    close_other(&kernel, &[("evidence", RUN)]);
    // A second close joins its evidence to the close that stands.
    close_other(&kernel, &[("evidence", PULL)]);
    let closed = mirror(&kernel);
    assert_eq!(held(&closed, "subjectOpen"), ["false"]);
    assert_eq!(held(&closed, "subjectClosedReason"), [format!("{NS}done")]);
    assert_eq!(held(&closed, "subjectEvidence"), [RUN, PULL]);
    assert_eq!(
        held(&closed, "mirrorVersion"),
        [(version + 2).to_string()],
        "a close adds one status event, and joining evidence adds an edit event"
    );

    reopen_other(&kernel);
    let reopened = mirror(&kernel);
    assert!(held(&reopened, "subjectClosedReason").is_empty());
    assert!(held(&reopened, "subjectEvidence").is_empty());
    assert_eq!(held(&reopened, "mirrorFormat"), ["2"]);
}

/// ★ Upgrade: a mirror as every release from 0.17.0 to 0.27.8 wrote it is read without a
/// rewrite, its party missing in words that name the older mirror and the refresh; a refresh
/// (the subject's next close, or the link sent again) moves it to format 2 in one update.
#[test]
fn an_older_mirror_reads_as_missing_until_a_refresh_after_the_close() {
    let kernel = host();
    let child = governed(&kernel, "close");
    close_other(&kernel, &[("evidence", RUN)]);
    as_an_older_release_wrote_it(&kernel);
    let fixture = mirror(&kernel);
    assert_eq!(
        fixture.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
        [
            "committedAt",
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
            "linkPresent",
            "linkType",
            "mirrorOf",
            "mirrorVersion",
            "onItem",
            "subjectOpen",
        ],
        "the shape 0.17.0 to 0.27.8 wrote (its template is unchanged since 0.17.0)"
    );
    assert_eq!(whys(&kernel, "close"), ["mirror from an older release"]);
    let close = &document(&kernel, None)["close"];
    assert_eq!(close["missing"][0]["class"], "needs-a-person");
    assert_eq!(
        close["requirements"][0]["parties"][0]["status"],
        "older-mirror"
    );
    let refused = format!(
        "{:?}",
        try_verb(
            &kernel,
            Verb::Sink,
            "urn:iki:ledger:close",
            &[("item", "1")]
        )
        .unwrap_err()
    );
    assert!(
        refused.contains(&format!(
            "{child} is in the ledger other, and its mirror here was written by an older release"
        )),
        "{refused}"
    );
    // Reading changed nothing.
    assert_eq!(mirror(&kernel), fixture);

    // A refresh after the subject's close: its close again (which joins the close that stands)
    // writes the mirror from the latest snapshot, in the new format, in one update.
    close_other(&kernel, &[]);
    let refreshed = mirror(&kernel);
    assert_eq!(held(&refreshed, "mirrorFormat"), ["2"]);
    assert_eq!(held(&refreshed, "subjectEvidence"), [RUN]);
    // Joining the close that stands is an edit, which adds an event: the version moves by one.
    assert_eq!(
        held(&refreshed, "mirrorVersion")[0].parse::<i64>().unwrap(),
        held(&fixture, "mirrorVersion")[0].parse::<i64>().unwrap() + 1
    );
    assert!(whys(&kernel, "close").is_empty());

    // The refresh the words name: the link sent again.
    as_an_older_release_wrote_it(&kernel);
    sink(
        &kernel,
        "urn:iki:ledger:other:link",
        &[
            ("item", "1"),
            ("content", "urn:iki:ledger:item:1"),
            ("type", "parent"),
        ],
    );
    assert!(whys(&kernel, "close").is_empty(), "{:?}", mirror(&kernel));
}

/// ★ The compare-and-set on `mirrorVersion` is unchanged: a refresh from an older snapshot
/// loses to a mirror that holds a greater version, whatever format either is in, and leaves it
/// whole.
#[test]
fn a_refresh_from_an_older_snapshot_still_loses_the_race() {
    let kernel = host();
    governed(&kernel, "close");
    // A concurrent writer from a later snapshot landed first: version 99, open, older format.
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "PREFIX ledger: <{NS}> WITH <urn:iki:ledger:graph:default> \
                 DELETE {{ ?m ledger:mirrorVersion ?v ; ledger:mirrorFormat ?f }} \
                 INSERT {{ ?m ledger:mirrorVersion 99 }} \
                 WHERE {{ ?m a ledger:Mirror ; ledger:mirrorVersion ?v ; ledger:mirrorFormat ?f }}"
            ),
        )],
    );
    let before = mirror(&kernel);
    // This close's own snapshot is far below 99, so its mirror write must change nothing.
    close_other(&kernel, &[("evidence", RUN)]);
    assert_eq!(mirror(&kernel), before);
    assert_eq!(held(&before, "mirrorVersion"), ["99"]);
    assert_eq!(whys(&kernel, "close"), ["mirror from an older release"]);
}

/// ★ An older release reading a format-2 mirror ignores the added facts: the queries 0.27.8
/// runs over a mirror (an item's inbound edges, and the step-1 missing branch) name only the
/// predicates they always named, so they answer the same rows over a new mirror as over one
/// that release wrote.
#[test]
fn an_older_release_reads_a_new_mirror_as_it_read_its_own() {
    let kernel = host();
    let child = governed(&kernel, "close");
    close_other(&kernel, &[("evidence", RUN)]);
    // The 0.27.8 reads, verbatim in their patterns (src/endpoints/across.rs `inbound_of`, and
    // the "in another ledger" branch of src/condition/missing.rq at 7fa1c5d).
    let older_reads = [
        format!(
            "SELECT ?item ?type ?subject ?open WHERE {{ GRAPH <urn:iki:ledger:graph:default> {{ \
             ?mirror a <{NS}Mirror> ; <{NS}onItem> ?item ; <{NS}linkType> ?type ; \
             <{NS}mirrorOf> ?subject ; <{NS}subjectOpen> ?open ; <{NS}linkPresent> true }} }} \
             ORDER BY ?item"
        ),
        format!(
            "PREFIX ledger: <{NS}> SELECT ?req ?party ?why WHERE {{ \
             GRAPH <urn:iki:ledger:graph:default> {{ \
             ?m a ledger:Mirror ; ledger:onItem ?item ; ledger:linkType ?link ; \
                ledger:mirrorOf ?party ; ledger:linkPresent true . \
             ?req ledger:partyLink ?link BIND(\"in another ledger\" AS ?why) }} }}"
        ),
    ];
    let new: Vec<String> = older_reads.iter().map(|q| select(&kernel, q)).collect();
    as_an_older_release_wrote_it(&kernel);
    let old: Vec<String> = older_reads.iter().map(|q| select(&kernel, q)).collect();
    assert_eq!(new, old);
    assert!(
        new[0].contains(&child) && new[0].contains("false"),
        "{}",
        new[0]
    );
    assert!(new[1].contains("in another ledger"), "{}", new[1]);
}

/// ★ Downgrade, then upgrade again: an older host that writes the mirror (its `write_mirror`
/// replaces every triple, here for a reopen and then a re-close as `wontfix`) can never leave a
/// stale `done` behind. The new facts are gone with the replaced mirror, so the party reads as
/// an older mirror, never as a `done` the subject no longer has; the next 0.27.9 write restores
/// format 2.
#[test]
fn an_older_hosts_write_never_leaves_a_stale_done_behind() {
    for reclose in [None, Some("wontfix")] {
        let kernel = host();
        governed(&kernel, "close");
        close_other(&kernel, &[("evidence", RUN)]);
        assert!(whys(&kernel, "close").is_empty());
        let before = held_mirror(&kernel);
        assert!(!before.open);
        assert_eq!(held(&mirror(&kernel), "mirrorFormat"), ["2"]);

        // The reopen an older host runs: one more status event, so one more version.
        reopen_other(&kernel);
        let reopened = held_mirror(&kernel);
        older_write(&kernel, &reopened, true, reopened.version);
        let rows = mirror(&kernel);
        for gone in ["mirrorFormat", "subjectClosedReason", "subjectEvidence"] {
            assert!(held(&rows, gone).is_empty(), "{gone} survived: {rows:?}");
        }
        assert_eq!(held(&rows, "subjectOpen"), ["true"]);
        assert_eq!(whys(&kernel, "close"), ["mirror from an older release"]);

        if let Some(reason) = reclose {
            // And its re-close as `wontfix`, written the same way at the next version.
            close_other(&kernel, &[("reason", reason)]);
            let closed = held_mirror(&kernel);
            older_write(&kernel, &closed, false, closed.version + 1);
            let rows = mirror(&kernel);
            for gone in ["mirrorFormat", "subjectClosedReason", "subjectEvidence"] {
                assert!(held(&rows, gone).is_empty(), "{gone} survived: {rows:?}");
            }
            assert_eq!(held(&rows, "subjectOpen"), ["false"]);
            assert_eq!(whys(&kernel, "close"), ["mirror from an older release"]);
            assert_eq!(met(&kernel, "close").trim(), "false");
        }

        // Upgraded again: the next write of this release restores format 2, and the party
        // reads from it.
        close_other(&kernel, &[("reason", "wontfix")]);
        let again = mirror(&kernel);
        assert_eq!(held(&again, "mirrorFormat"), ["2"]);
        assert!(!whys(&kernel, "close").contains(&"mirror from an older release".to_string()));
    }
}

/// The compare-and-set a mirror write is, run as this release runs it, from a snapshot
/// (`rows`, a mirror read earlier): it lands only while the mirror holds no greater version.
fn replay(kernel: &Kernel, m: &Held, rows: &[(String, String)]) {
    let version = held(rows, "mirrorVersion")[0].clone();
    let mut template = format!(
        "{XSD}<{mirror}> a <{NS}Mirror> ; <{NS}onItem> <{target}> ; <{NS}linkType> <{link}> ; \
         <{NS}mirrorOf> <{subject}> ; <{NS}subjectOpen> {open} ; \
         <{NS}linkPresent> true ; <{NS}mirrorVersion> {version} ; \
         <{NS}mirrorFormat> 2 ; <{NS}committedAt> \"2026-01-01T00:00:00.000Z\"^^xsd:dateTime",
        mirror = m.mirror,
        target = m.target,
        link = m.link,
        subject = m.subject,
        open = held(rows, "subjectOpen")[0],
    );
    for predicate in ["subjectClosedReason", "subjectEvidence"] {
        for object in held(rows, predicate) {
            template.push_str(&format!(" ; <{NS}{predicate}> <{object}>"));
        }
    }
    let update = format!(
        "{} WITH <urn:iki:ledger:graph:default> DELETE {{ <{mirror}> ?p ?o }} \
         INSERT {{ {template} . }} \
         WHERE {{ <{target}> a <{NS}Item> . \
           OPTIONAL {{ <{mirror}> <{NS}mirrorVersion> ?held }} \
           FILTER(!BOUND(?held) || ?held <= {version}) OPTIONAL {{ <{mirror}> ?p ?o }} }}",
        // the PREFIX line goes first
        XSD,
        mirror = m.mirror,
        target = m.target,
    )
    .replacen(&format!("{XSD}<"), "<", 1);
    sink(kernel, "urn:iki:store:update", &[("content", &update)]);
}

/// ★ Two re-closes of an already closed subject, one `wontfix` and one `done`, whose mirror
/// writes land in the opposite order: the verdict edit adds an event, so the version moves with
/// each, the later write is the greater version, and the earlier one's late write is refused.
/// The mirror always matches the subject's final verdict, and the parent never counts a
/// `wontfix` as met.
#[test]
fn two_recloses_whose_mirror_writes_cross_leave_the_mirror_with_the_final_verdict() {
    for (first, second) in [("wontfix", "done"), ("done", "wontfix")] {
        let kernel = host();
        governed(&kernel, "close");
        close_other(&kernel, &[("reason", "done"), ("evidence", RUN)]);
        let m = held_mirror(&kernel);

        close_other(&kernel, &[("reason", first)]);
        let earlier = mirror(&kernel);
        close_other(&kernel, &[("reason", second)]);
        let later = mirror(&kernel);
        let (v1, v2) = (
            held(&earlier, "mirrorVersion")[0].parse::<i64>().unwrap(),
            held(&later, "mirrorVersion")[0].parse::<i64>().unwrap(),
        );
        assert!(m.version < v1 && v1 < v2, "{} {v1} {v2}", m.version);

        // The earlier re-close's mirror write lands last, from its older snapshot.
        replay(&kernel, &m, &earlier);
        let after = mirror(&kernel);
        assert_eq!(
            held(&after, "subjectClosedReason"),
            [format!("{NS}{second}")],
            "the mirror must say the final verdict"
        );
        assert_eq!(held(&after, "mirrorVersion"), [v2.to_string()]);
        let counted = whys(&kernel, "close").is_empty();
        assert_eq!(counted, second == "done", "{after:?}");
    }
}

/// ★ A 0.27.8 re-close writes no event, so its mirror write lands at the SAME version the
/// 0.27.9 write held: close with evidence (format 2, reason `done`), then the older write at
/// that version replaces the mirror, and the new facts are gone.
#[test]
fn an_older_write_at_the_same_version_replaces_the_new_facts() {
    let kernel = host();
    governed(&kernel, "close");
    close_other(&kernel, &[("evidence", RUN)]);
    assert!(whys(&kernel, "close").is_empty());
    let m = held_mirror(&kernel);
    assert_eq!(held(&mirror(&kernel), "mirrorFormat"), ["2"]);
    assert_eq!(held(&mirror(&kernel), "subjectClosedReason").len(), 1);
    older_write(&kernel, &m, false, m.version);
    let rows = mirror(&kernel);
    for gone in ["mirrorFormat", "subjectClosedReason", "subjectEvidence"] {
        assert!(held(&rows, gone).is_empty(), "{gone} survived: {rows:?}");
    }
    assert_eq!(whys(&kernel, "close"), ["mirror from an older release"]);
    assert_eq!(met(&kernel, "close").trim(), "false");
}
