//! Worked examples and readiness integration for ledger #4826.
mod common;

use common::*;
use ikigai_core::{Capability, Error, Fallback, Kernel, Space, Verb};
use serde_json::Value;
use std::sync::Arc;

const NEXT: &str = "urn:iki:ledger:next";
const ITEM: &str = "urn:iki:ledger:item:1";
const CONDITION: &str = "urn:iki:ledger:item:1:condition";
const MET: &str = "urn:iki:ledger:item:1:condition:use:ready:met";
const ACK: &str = "urn:iki:ledger:acknowledgment";
const JOB: &str = "urn:iki:host:gonk:client:release-job";
const RUN: &str = "https://github.com/acme/lib/actions/runs/77";
const JOB_RAN: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ; ledger:requires [
    rdfs:label "release job has run" ;
    ledger:partyPrincipal <urn:iki:host:gonk:client:release-job> ;
    ledger:evidenceKind kind:github-actions-run
] ."#;
const CHILDREN: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ; ledger:requires [
    rdfs:label "each pin move has a CI run" ;
    ledger:partyLink ledger:parent ;
    ledger:partyLabel "pin-move" ;
    ledger:minParties 2 ;
    ledger:evidenceKind kind:github-actions-run
] ."#;

fn configured(store: ikigai_store::DurableStore) -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            ikigai_ledger::SpaceConfig::default()
                .evidence_kinds(ikigai_ledger::condition::shipped_evidence_kinds()),
        )) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(TickingClock::default()))
}

fn host() -> Kernel {
    configured(ikigai_store::DurableStore::in_memory().unwrap())
}

fn declare(kernel: &Kernel, turtle: &str) -> String {
    sink(kernel, CONDITION, &[("when", "ready"), ("content", turtle)])
}

fn link(kernel: &Kernel, from: &str, to: &str, kind: &str) {
    sink(
        kernel,
        "urn:iki:ledger:link",
        &[("item", from), ("content", to), ("type", kind)],
    );
}

fn close(kernel: &Kernel, item: &str, evidence: &str) {
    sink(
        kernel,
        "urn:iki:ledger:close",
        &[("item", item), ("evidence", evidence)],
    );
}

fn json(kernel: &Kernel, iri: &str) -> Value {
    serde_json::from_str(&source(kernel, iri, &[("as", "application/json")])).unwrap()
}

fn ready(kernel: &Kernel, count: u64) {
    assert_eq!(json(kernel, NEXT)["ready"], count);
    assert_eq!(
        json(kernel, "urn:iki:ledger:ledgers")["ledgers"][0]["ready"],
        count
    );
    let ttl = source(kernel, "urn:iki:ledger:ledgers", &[("as", "text/turtle")]);
    assert!(
        ttl.contains(&format!("ledger:readyCount {count} .")),
        "{ttl}"
    );
}

fn job() -> Capability {
    Capability::scoped([
        "urn:cap:ledger:comment:default".to_string(),
        graph_read("default"),
        graph_write("default"),
    ])
    .with_principal(JOB)
    .unwrap()
}

#[test]
fn one_item_to_close_is_still_a_blocks_link() {
    let kernel = kernel();
    append(&kernel, "Deploy the release", &[]);
    append(&kernel, "Publish the release", &[]);
    link(&kernel, "2", "1", "blocks");
    let next = source(&kernel, NEXT, &[]);
    assert!(next.contains("not #1: blocked by #2"), "{next}");
    ready(&kernel, 1);
    close(&kernel, "2", "");
    assert!(source(&kernel, NEXT, &[]).contains("Deploy the release"));
    ready(&kernel, 1);
}

#[test]
fn labeled_children_join_the_set_and_each_needs_standing_close_evidence() {
    let kernel = host();
    append(&kernel, "Roll out the release", &[]);
    declare(&kernel, CHILDREN);
    let missing = &json(&kernel, NEXT)["excluded"][0]["missing"];
    assert_eq!(missing["why"], "too few parties");
    assert_eq!(missing["party"], Value::Null);
    assert!(source(&kernel, NEXT, &[]).contains("needs at least 2 linked parties"));
    for title in ["Move the web pin", "Move the CLI pin"] {
        let child = append(&kernel, title, &[("labels", "pin-move")]);
        link(&kernel, &child, "1", "parent");
    }
    let detail = source(&kernel, NEXT, &[]);
    assert!(
        detail.contains("each pin move has a CI run: #2 is open"),
        "{detail}"
    );
    close(&kernel, "2", RUN);
    close(&kernel, "3", "");
    assert!(source(&kernel, NEXT, &[]).contains("#3 has not shown a CI run"));
    let row = &json(&kernel, NEXT)["excluded"][0]["missing"];
    assert_eq!(row["why"], "evidence missing");
    assert_eq!(
        row["kind"],
        "urn:iki:ledger:evidence-kind:name:github-actions-run"
    );
    close(&kernel, "3", RUN);
    assert_eq!(ok(&kernel, Verb::Exists, MET, &[]), "true\n");
    ready(&kernel, 1);

    // A later child only joins once it holds the label.
    append(&kernel, "Move the docs pin", &[]);
    link(&kernel, "4", "1", "parent");
    ready(&kernel, 2);
    sink(
        &kernel,
        "urn:iki:ledger:label",
        &[("item", "4"), ("content", "pin-move")],
    );
    ready(&kernel, 1);
    assert!(source(&kernel, NEXT, &[]).contains("#4 is open"));
    close(&kernel, "4", RUN);
    ready(&kernel, 1);
    sink(&kernel, "urn:iki:ledger:reopen", &[("item", "4")]);
    close(&kernel, "4", "");
    assert!(source(&kernel, NEXT, &[]).contains("#4 has not shown a CI run"));
}

#[test]
fn scheduled_job_holds_next_until_its_principal_acknowledges() {
    let kernel = host();
    append(&kernel, "Check the release", &[]);
    let declared = declare(&kernel, JOB_RAN);
    assert!(declared.starts_with("declared a ready condition on #1 with 1 requirement"));
    assert!(declared.ends_with("a host without ready-condition support can offer or claim this item without checking its ready condition\n"));
    let next = source(&kernel, NEXT, &[]);
    assert_eq!(next, format!("nothing is ready (1 open item excluded)\npolicy: priority-recency\n  not #1: waiting on its ready condition: release job has run: {JOB} has not acknowledged\n"));
    let excluded = &json(&kernel, NEXT)["excluded"][0];
    assert_eq!(excluded["why"], "ready-condition");
    let counts = source(
        &kernel,
        NEXT,
        &[("excluded", "count"), ("as", "application/json")],
    );
    let counts: serde_json::Value = serde_json::from_str(&counts).unwrap();
    assert_eq!(counts["excluded_counts"]["ready-condition"], 1);
    assert_eq!(counts["ranking"], serde_json::json!([]));
    assert!(!source(&kernel, NEXT, &[("excluded", "none")]).contains(JOB));
    assert_eq!(excluded["missing"]["party"], JOB);
    assert_eq!(excluded["missing"]["why"], "not acknowledged");
    assert_eq!(excluded["missing"]["label"], "release job has run");
    let item = source(&kernel, ITEM, &[]);
    assert!(item.lines().any(|line| line == format!("ready condition: not met, 0 of 1 requirement; waiting on Release job has run: {JOB} has not acknowledged; see {CONDITION}")), "{item}");
    assert_eq!(json(&kernel, ITEM)["conditions"]["ready"]["met"], false);
    assert!(json(&kernel, ITEM)["conditions"]["ready"]["waiting_on"]
        .as_str()
        .unwrap()
        .contains("has not acknowledged"));
    let resource = source(&kernel, CONDITION, &[]);
    assert!(resource.starts_with("#1: no close condition. Ready condition not met; 0 of 1 requirement met.\nReady requirements:\n"));
    assert!(source(&kernel, ITEM, &[("as", "text/turtle")]).contains("readyWhen"));
    assert!(source(&kernel, CONDITION, &[("as", "text/turtle")]).contains("not acknowledged"));
    assert_eq!(ok(&kernel, Verb::Exists, MET, &[]), "false\n");
    ready(&kernel, 0);

    let receipt = try_as(
        &kernel,
        &job(),
        Verb::Sink,
        ACK,
        &[
            ("item", "1"),
            ("when", "ready"),
            ("requirement", "1"),
            ("evidence", RUN),
            ("as", "application/json"),
        ],
    )
    .unwrap();
    assert_eq!(ok(&kernel, Verb::Exists, MET, &[]), "true\n");
    ready(&kernel, 1);
    assert!(source(&kernel, NEXT, &[]).contains("Check the release"));
    let receipt: Value = serde_json::from_str(&receipt).unwrap();
    let ack = receipt["comment"]["id"].as_str().unwrap();
    try_as(
        &kernel,
        &job(),
        Verb::Sink,
        ACK,
        &[("item", "1"), ("withdraw", ack)],
    )
    .unwrap();
    ready(&kernel, 0);
}

#[test]
fn a_blocks_edge_and_ready_condition_are_independent_and_claim_is_guarded() {
    let kernel = host();
    append(&kernel, "Check the release", &[]);
    append(&kernel, "Publish the release", &[]);
    link(&kernel, "2", "1", "blocks");
    declare(&kernel, JOB_RAN);
    assert!(source(&kernel, NEXT, &[]).contains("not #1: blocked by #2"));
    close(&kernel, "2", "");
    assert!(source(&kernel, NEXT, &[]).contains("not #1: waiting on its ready condition"));
    assert!(
        source(&kernel, "urn:iki:ledger:items", &[("without", "blocked")])
            .contains("Check the release")
    );
    let claim = try_verb(
        &kernel,
        Verb::Sink,
        "urn:iki:ledger:claim",
        &[("item", "1"), ("content", "dispatcher")],
    );
    match claim {
        Err(Error::Conflict(message)) => {
            assert!(message.contains("Release job has run"), "{message}")
        }
        other => panic!("expected a ready condition refusal: {other:?}"),
    }
}

#[test]
fn next_names_a_mixed_cycle_when_the_filter_admits_an_item_in_it() {
    let kernel = host();
    append(&kernel, "Check the release", &[]);
    append(&kernel, "Publish the release", &[("labels", "pin-move")]);
    link(&kernel, "2", "1", "parent");
    link(&kernel, "1", "2", "blocks");
    declare(&kernel, CHILDREN);
    // a filter that admits no item of the cycle no longer refuses (ledger #5111)
    assert!(try_verb(&kernel, Verb::Source, NEXT, &[("labels", "irrelevant")]).is_ok());
    let error = try_verb(&kernel, Verb::Source, NEXT, &[("labels", "pin-move")]).unwrap_err();
    let Error::Endpoint(words) = error else {
        panic!("{error:?}")
    };
    assert!(words.contains("cycle through a ready condition"), "{words}");
    assert!(
        words.contains("#1 waits for #2 waits for #1")
            || words.contains("#2 waits for #1 waits for #2"),
        "{words}"
    );
    assert!(words.ends_with("Remove a blocks link or change a ready condition in the cycle."));
}

#[test]
fn ready_and_close_are_separate_and_overridable_is_refused_on_ready() {
    let kernel = host();
    append(&kernel, "Check the release", &[]);
    let content = JOB_RAN.replace(
        "ledger:Condition ;",
        "ledger:Condition ; ledger:overridable true ;",
    );
    let error = try_verb(
        &kernel,
        Verb::Sink,
        CONDITION,
        &[("when", "ready"), ("content", &content)],
    )
    .unwrap_err();
    let Error::InvalidArgument { name, detail } = error else {
        panic!("{error:?}")
    };
    assert_eq!(name, "content");
    assert_eq!(detail, "ledger:overridable is only for close conditions; remove it from the ready condition. Nothing was written.");
    assert_eq!(json(&kernel, CONDITION)["ready"], Value::Null);
    sink(&kernel, CONDITION, &[("content", &content)]);
    assert_eq!(
        json(&kernel, NEXT)["ready"],
        1,
        "a close condition alone does not hold next"
    );
    declare(&kernel, JOB_RAN);
    let both = json(&kernel, CONDITION);
    assert_eq!(both["close"]["met"], false);
    assert_eq!(both["ready"]["met"], false);
    assert_eq!(both["close"]["overridable"], true);
    assert!(both["ready"].get("overridable").is_none());
    let requirement = both["ready"]["requirements"][0]["iri"].as_str().unwrap();
    try_as(
        &kernel,
        &job(),
        Verb::Sink,
        ACK,
        &[
            ("item", "1"),
            ("requirement", requirement),
            ("evidence", RUN),
        ],
    )
    .unwrap();
    assert_eq!(ok(&kernel, Verb::Exists, MET, &[]), "true\n");
    declare(&kernel, JOB_RAN);
    assert_eq!(ok(&kernel, Verb::Exists, MET, &[]), "false\n");
    assert_eq!(
        delete(&kernel, CONDITION, &[("when", "ready")]),
        "removed the ready condition from #1; its acknowledgments stay as comments\n"
    );
    let after = json(&kernel, CONDITION);
    assert_eq!(after["close"], both["close"]);
    assert_eq!(after["ready"], Value::Null);
    assert!(source(&kernel, ITEM, &[]).contains("Acknowledged"));
}

#[test]
fn an_unknown_kind_on_a_ready_condition_fails_closed_and_the_doctor_names_it() {
    let store = ikigai_store::DurableStore::in_memory().unwrap();
    // Both spaces must be bound before either can serve a cached read.
    let reader = kernel_over(store.clone());
    let writer = configured(store);
    append(&writer, "Check the release", &[]);
    declare(&writer, JOB_RAN);
    try_as(
        &writer,
        &job(),
        Verb::Sink,
        ACK,
        &[("item", "1"), ("requirement", "1"), ("evidence", RUN)],
    )
    .unwrap();
    ready(&writer, 1);
    ready(&reader, 0);
    let doctor = source(&reader, "urn:iki:ledger:doctor", &[]);
    assert!(doctor.contains("condition-unknown-kind #1's ready condition names the evidence kind urn:iki:ledger:evidence-kind:name:github-actions-run"), "{doctor}");
    assert!(doctor.contains("item:1:condition when=ready"), "{doctor}");
}

#[test]
fn a_party_in_another_ledger_counts_as_missing_even_after_it_closes() {
    let kernel = host();
    let local = append_iri(&kernel, "Roll out the release", &[]);
    sink(
        &kernel,
        "urn:iki:ledger:remote:append",
        &[("content", "Move the remote pin")],
    );
    sink(
        &kernel,
        "urn:iki:ledger:remote:link",
        &[("item", "1"), ("content", &local), ("type", "parent")],
    );
    sink(
        &kernel,
        "urn:iki:ledger:remote:close",
        &[("item", "1"), ("evidence", RUN)],
    );
    declare(&kernel, &CHILDREN.replace("ledger:minParties 2 ;", ""));
    let plain = source(&kernel, NEXT, &[]);
    assert!(
        plain.contains("in the ledger remote; its close evidence is not mirrored here"),
        "{plain}"
    );
    assert_eq!(
        json(&kernel, NEXT)["excluded"][0]["missing"]["why"],
        "in another ledger"
    );
}

#[test]
fn next_names_a_cycle_made_only_of_ready_conditions() {
    let kernel = host();
    append(&kernel, "Prepare the release", &[]);
    append(&kernel, "Check the release", &[]);
    link(&kernel, "1", "2", "related");
    let condition = CHILDREN
        .replace("ledger:parent", "ledger:related")
        .replace("ledger:minParties 2 ;", "")
        .replace("ledger:partyLabel \"pin-move\" ;", "");
    declare(&kernel, &condition);
    sink(
        &kernel,
        "urn:iki:ledger:item:2:condition",
        &[("when", "ready"), ("content", &condition)],
    );
    let error = try_verb(&kernel, Verb::Source, NEXT, &[])
        .unwrap_err()
        .to_string();
    assert!(error.contains("cycle through a ready condition"), "{error}");
    assert!(
        error.contains("#1 waits for #2 waits for #1")
            || error.contains("#2 waits for #1 waits for #2"),
        "{error}"
    );
}

#[test]
fn closing_an_item_does_not_consult_its_unmet_ready_condition() {
    let kernel = host();
    append(&kernel, "Check the release", &[]);
    declare(&kernel, JOB_RAN);
    ready(&kernel, 0);
    close(&kernel, "1", "");
    assert_eq!(json(&kernel, NEXT)["excluded"], serde_json::json!([]));
}

#[test]
fn ready_claims_use_the_published_grants_and_record_early_starts() {
    let kernel = host();
    append(&kernel, "Check the release", &[]);
    declare(&kernel, JOB_RAN);
    let worker = Capability::scoped([
        "urn:cap:ledger:claim:default".to_string(),
        graph_read("default"),
        graph_write("default"),
    ])
    .with_principal("urn:example:worker")
    .unwrap();
    let first = try_as(
        &kernel,
        &worker,
        Verb::Sink,
        "urn:iki:ledger:default:claim",
        &[("item", "1"), ("content", "worker")],
    );
    assert!(
        matches!(first, Err(Error::Conflict(ref detail)) if detail.contains("Release job has run") && detail.contains("early=true")),
        "{first:?}"
    );
    let early = try_as(
        &kernel,
        &worker,
        Verb::Sink,
        "urn:iki:ledger:claim",
        &[
            ("item", "1"),
            ("content", "worker"),
            ("early", "true"),
            ("lease", "1h"),
        ],
    )
    .unwrap();
    assert!(early.contains("claimed"), "{early}");
    let event = select(&kernel, "SELECT ?e WHERE { GRAPH <urn:iki:ledger:graph:default> { ?e a <https://ikigai-rs.dev/ns/ledger#ClaimEvent> ; <https://ikigai-rs.dev/ns/ledger#claimedEarly> true . } }");
    assert!(event.contains(":claim:"), "{event}");
    let history = source(&kernel, "urn:iki:ledger:item:1:history", &[]);
    assert!(
        history.contains("started early, bypassing the ready condition"),
        "{history}"
    );
    let history_json = source(
        &kernel,
        "urn:iki:ledger:item:1:history",
        &[("as", "application/json")],
    );
    let history_json: Value = serde_json::from_str(&history_json).unwrap();
    assert!(
        history_json["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["claimed_early"] == true),
        "{history_json}"
    );
    for args in [
        vec![
            ("item", "1"),
            ("content", "worker"),
            ("renew", "true"),
            ("lease", "1h"),
        ],
        vec![("item", "1"), ("content", "worker"), ("lease", "1h")],
    ] {
        let renewed = try_as(&kernel, &worker, Verb::Sink, "urn:iki:ledger:claim", &args).unwrap();
        assert!(
            renewed.contains("renewed") || renewed.contains("claimed"),
            "{renewed}"
        );
    }
}

#[test]
fn claim_succeeds_once_the_ready_condition_is_met_and_without_a_condition() {
    let kernel = host();
    append(&kernel, "Check the release", &[]);
    append(&kernel, "Ordinary item", &[]);
    declare(&kernel, JOB_RAN);
    let refused = try_verb(
        &kernel,
        Verb::Sink,
        "urn:iki:ledger:claim",
        &[("item", "1"), ("content", "worker")],
    );
    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    try_as(
        &kernel,
        &job(),
        Verb::Sink,
        ACK,
        &[
            ("item", "1"),
            ("when", "ready"),
            ("requirement", "1"),
            ("evidence", RUN),
        ],
    )
    .unwrap();
    let worker = Capability::scoped([
        "urn:cap:ledger:claim:default".to_string(),
        graph_read("default"),
        graph_write("default"),
    ]);
    for item in ["1", "2"] {
        let answer = try_as(
            &kernel,
            &worker,
            Verb::Sink,
            "urn:iki:ledger:default:claim",
            &[("item", item), ("content", "worker")],
        )
        .unwrap();
        assert!(answer.contains("claimed"), "{answer}");
    }
}

#[test]
fn ready_and_revisit_conditions_are_independent_after_the_merge() {
    let kernel = host();
    append(&kernel, "Review release", &[]);
    append(&kernel, "Evidence task", &[]);
    link(&kernel, "2", "1", "parent");
    declare(&kernel, JOB_RAN);
    sink(&kernel, "urn:iki:ledger:defer", &[("item", "1")]);
    let revisit = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
[] a ledger:Condition ; ledger:requires [ rdfs:label "task closed" ; ledger:partyLink ledger:parent ] ."#;
    sink(
        &kernel,
        CONDITION,
        &[("when", "revisit"), ("content", revisit)],
    );
    assert_eq!(ok(&kernel, Verb::Exists, MET, &[]), "false\n");
    assert_eq!(
        ok(
            &kernel,
            Verb::Exists,
            "urn:iki:ledger:item:1:condition:use:revisit:met",
            &[]
        ),
        "false\n"
    );
    close(&kernel, "2", "");
    assert_eq!(
        ok(
            &kernel,
            Verb::Exists,
            "urn:iki:ledger:item:1:condition:use:revisit:met",
            &[]
        ),
        "true\n"
    );
    assert_eq!(ok(&kernel, Verb::Exists, MET, &[]), "false\n");
    delete(&kernel, CONDITION, &[("when", "ready")]);
    assert_eq!(
        ok(
            &kernel,
            Verb::Exists,
            "urn:iki:ledger:item:1:condition:use:revisit:met",
            &[]
        ),
        "true\n"
    );
}

#[test]
fn early_without_an_unmet_condition_records_a_plain_claim() {
    let kernel = host();
    append(&kernel, "Check the release", &[]);
    append(&kernel, "Ordinary item", &[]);
    declare(&kernel, JOB_RAN);
    try_as(
        &kernel,
        &job(),
        Verb::Sink,
        ACK,
        &[
            ("item", "1"),
            ("when", "ready"),
            ("requirement", "1"),
            ("evidence", RUN),
        ],
    )
    .unwrap();
    assert_eq!(ok(&kernel, Verb::Exists, MET, &[]), "true\n");
    for item in ["2", "1"] {
        let answer = sink(
            &kernel,
            "urn:iki:ledger:claim",
            &[("item", item), ("content", "worker"), ("early", "true")],
        );
        assert!(answer.contains("claimed by worker"), "{answer}");
        let history = source(&kernel, &format!("urn:iki:ledger:item:{item}:history"), &[]);
        assert!(
            history.lines().any(|line| line.ends_with("  claim worker")),
            "{history}"
        );
    }
    let events: Value = serde_json::from_str(&select(&kernel,
        "SELECT ?e WHERE { GRAPH <urn:iki:ledger:graph:default> { ?e <https://ikigai-rs.dev/ns/ledger#claimedEarly> ?value . } }"
    )).unwrap();
    assert_eq!(events["results"]["bindings"], serde_json::json!([]));
}
