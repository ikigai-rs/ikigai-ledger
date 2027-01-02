//! **Every action this crate binds, under exactly the grant list `README.md` publishes.**
//!
//! # Why this file exists, which is a defect and not a plan
//!
//! 0.2.0 narrowed every store scope this crate declares from the broad dataset tokens to
//! the per-graph family, and the suite proved it — for `append`, for `items`, for
//! `ledgers`. It did not prove it for `item:{id}`, because **every `item:{id}` read in the
//! suite ran under root**, and root holds every token by definition. So `item:{id}`'s
//! `Source` and `Exists` went on declaring `urn:cap:store:read`, the whole dataset, and
//! nothing noticed: a caller holding exactly [`published_grants`] could list a ledger and
//! file into it and was **denied reading a single item out of it**, with the only
//! workaround being the grant 0.2.0 exists to stop needing.
//!
//! The one-token fix is in `endpoints.rs`. This file is the part that keeps it fixed.
//!
//! # The shape, which is the actual deliverable
//!
//! A grant list that is correct for *most* actions is not a boundary, so a hand-kept list
//! of positive tests is not the fix either — it has the same hole, one action further on.
//! [`the_published_grant_list_is_sufficient_for_every_action_this_crate_binds`] instead:
//!
//! 1. reads **every** `(endpoint, verb)` pair off `ikigai_ledger::space()` itself, by
//!    enumerating its bindings and asking each endpoint to `describe()` — so a new
//!    resource, or a new verb on an old one, joins the set the moment it is bound;
//! 2. refuses to pass if any of them has no scripted invocation below, and refuses to
//!    pass if the script names an action that is not bound (a row left behind by a
//!    rename);
//! 3. runs the whole script against a live ledger under [`published_grants`] **and
//!    nothing more**, asserting every step succeeds.
//!
//! Step 3 is what step 1 exists to make exhaustive. It is a *positive* check on purpose:
//! this suite was already thick with refusals, and the hole was on the other side — the
//! grants a caller is told to hold turning out not to be enough.
//!
//! ⚠ **What it does not prove.** That the grants are *necessary*, action by action — an
//! action declaring a scope it never needs would pass here. The negative direction is
//! `tests/ledgers.rs` (a grant for one ledger refused at another, eight doors) and
//! `tests/endpoints.rs` (read cannot write, write cannot delete). The two halves are only
//! useful together: this one says the published list is enough, those say it is not more
//! than enough.

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use ikigai_core::{Capability, Fallback, Iri, Kernel, Request, Resolution, Scope, Space, Verb};
use ikigai_ledger::SpaceConfig;
use ikigai_store::DurableStore;

use common::*;

/// The ledger the whole script runs in. A *named* one, never `default`, so a scope that
/// silently ignored the ledger segment would still have to name this graph.
const LEDGER: &str = "acme";

/// Where the script's kernel reads enrollment, and the principal it enrolls as an importer.
const PARTICIPANTS: &str = "urn:collab:grants:participants";
const IMPORTER: &str = "urn:iki:gonk:client:grants-importer";

/// The grant list `README.md`'s table publishes for one ledger — **ten tokens, every one
/// of them naming that ledger, and nothing else at all.** The eighth, the graveyard's READ
/// grant, arrived with purge reaching deleted items: a purge reads the graveyard to find what
/// a delete archived, and the store refuses a `DELETE … WHERE` over it without that grant. The
/// ninth and tenth, the session graph's read and write grants, arrived with session summaries in
/// a graph of their own (ledger #3661).
///
/// ★ Read it as the operator's config line, because that is what it is, and keep it
/// literal: this is the same list as `tests/ledgers.rs::grants_for`, deliberately written
/// out twice rather than shared, because the two files assert opposite things about it and
/// a shared helper would let one of them quietly widen it for the other.
/// The version id of the script's retitle of #1: that edit's `ledger:itemRevision`.
const RETITLE_VERSION: u64 = 1;

fn published_grants(ledger: &str) -> Capability {
    Capability::scoped([
        format!("urn:cap:ledger:read:{ledger}"),
        format!("urn:cap:ledger:write:{ledger}"),
        format!("urn:cap:ledger:delete:{ledger}"),
        format!("urn:cap:ledger:purge:{ledger}"),
        graph_read(ledger),
        graph_write(ledger),
        graveyard_write(ledger),
        graveyard_read(ledger),
        session_read(ledger),
        session_write(ledger),
    ])
}

/// One `(endpoint, verb)` pair, spelled so a failure names the thing that is missing.
fn action(endpoint: &str, verb: Verb) -> String {
    format!("{endpoint} {verb:?}")
}

/// A bound grammar's pattern, expanded into one IRI that really resolves — the template
/// variables this crate's grammars capture and nothing else. An unexpanded `{` left in the
/// result means a new kind of binding arrived and this expansion has not been taught about
/// it, which is a panic rather than a miss.
fn concrete(pattern: &str) -> String {
    let iri = pattern
        .replace("{ledger}", LEDGER)
        .replace("{id}", "1")
        .replace("{name}", "leverage")
        .replace("{value}", "filed")
        .replace("{holder}", "none")
        .replace("{use}", "close")
        .replace("{v}", "1");
    assert!(
        !iri.contains('{'),
        "`{pattern}` has a template variable this test cannot expand; teach `concrete` \
         about it rather than dropping the binding from the sweep"
    );
    iri
}

/// **Every action this crate binds, read off the space rather than written down here.**
///
/// `EndpointSpace` enumerates its bindings, each binding's grammar can spell its own
/// pattern, and resolving that pattern hands back the endpoint — so `describe()` is
/// reachable without this file knowing a single resource name. `Description::action_specs`
/// drops `Meta`, which is right: the kernel never gates it, so there is no grant to check.
fn bound_actions() -> BTreeSet<String> {
    let space = ikigai_ledger::space();
    let scope = Scope::empty();
    let mut actions = BTreeSet::new();
    for entry in space
        .entries()
        .expect("an EndpointSpace enumerates its bindings")
    {
        let iri = Iri::parse(concrete(&entry.pattern)).expect("an expanded pattern is an IRI");
        let request = Request::new(Verb::Meta, iri);
        let Resolution::Hit(resolved) = space.resolve(&request, &scope) else {
            panic!(
                "`{}` does not resolve its own pattern `{}`",
                entry.endpoint, entry.pattern
            );
        };
        for spec in resolved.endpoint.describe().action_specs() {
            actions.insert(action(&entry.endpoint, spec.verb));
        }
    }
    assert!(!actions.is_empty(), "the ledger space binds nothing");
    actions
}

/// One scripted invocation, in the order it has to run.
struct Step {
    /// The endpoint it exercises — matched against [`bound_actions`], so a rename here
    /// without a rename there fails.
    endpoint: &'static str,
    verb: Verb,
    iri: String,
    args: Vec<(&'static str, &'static str)>,
    /// Whether it runs as the principal [`PARTICIPANTS`] enrolls: the published list, a principal
    /// and that graph's read grant, which is what being an importer adds (ledger #2843).
    importer: bool,
}

fn step(
    endpoint: &'static str,
    verb: Verb,
    iri: String,
    args: &[(&'static str, &'static str)],
) -> Step {
    Step {
        endpoint,
        verb,
        iri,
        args: args.to_vec(),
        importer: false,
    }
}

/// A close condition whose one party is the import principal.
const CONDITION: &str = "@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
[] a ledger:Condition ; ledger:requires [ rdfs:label \"the importer signs off\" ;
   ledger:partyPrincipal <urn:iki:gonk:client:grants-importer> ] .";

/// [`step`], as the import principal.
fn importer_step(
    endpoint: &'static str,
    verb: Verb,
    iri: String,
    args: &[(&'static str, &'static str)],
) -> Step {
    Step {
        importer: true,
        ..step(endpoint, verb, iri, args)
    }
}

/// The script: real work on a live ledger, in an order where each step has something to
/// act on.
///
/// ★ Every step is a *use* and not a probe — an untag removes a tag that was really added,
/// an unlink removes an edge that was really drawn, a purge destroys an item that was
/// really filed. An invocation that failed its own arguments would pass a capability check
/// and fail here, which is the point of running it rather than inspecting the contract.
fn script() -> Vec<Step> {
    let at = |resource: &str| format!("urn:iki:ledger:{LEDGER}:{resource}");
    vec![
        // Two items, so `link` has both ends.
        step(
            "ledger-append",
            Verb::Sink,
            at("append"),
            &[("content", "The first item\n\nWith a body.")],
        ),
        step(
            "ledger-append",
            Verb::Sink,
            at("append"),
            &[("content", "The second item")],
        ),
        step("ledger-items", Verb::Source, at("items"), &[]),
        step("ledger-count", Verb::Source, at("count"), &[]),
        step("ledger-counts", Verb::Source, at("counts"), &[]),
        step("ledger-transition", Verb::Source, at("transition"), &[]),
        step("ledger-item", Verb::Source, at("item:1"), &[]),
        step("ledger-item", Verb::Exists, at("item:1"), &[]),
        // A close condition on #2 (ledger #4825): declared and removed under write:, read
        // under read:, and acknowledged by its principal party under the comment grant (the
        // import principal here, the one principal this script's grants carry).
        step(
            "ledger-condition",
            Verb::Sink,
            at("item:2:condition"),
            &[("content", CONDITION)],
        ),
        step(
            "ledger-condition",
            Verb::Source,
            at("item:2:condition"),
            &[],
        ),
        step(
            "ledger-condition-met",
            Verb::Exists,
            at("item:2:condition:use:close:met"),
            &[],
        ),
        step(
            "ledger-condition-stuck",
            Verb::Exists,
            at("item:2:condition:use:close:stuck"),
            &[],
        ),
        importer_step(
            "ledger-acknowledgment",
            Verb::Sink,
            at("acknowledgment"),
            &[("item", "#2"), ("requirement", "1")],
        ),
        step(
            "ledger-condition",
            Verb::Delete,
            at("item:2:condition"),
            &[],
        ),
        step(
            "ledger-evidence-kind",
            Verb::Source,
            "urn:iki:ledger:evidence-kind:name:github-pull".to_string(),
            &[],
        ),
        step(
            "ledger-evidence-kind",
            Verb::Exists,
            "urn:iki:ledger:evidence-kind:name:github-pull".to_string(),
            &[],
        ),
        step(
            "ledger-item",
            Verb::Sink,
            at("item:1"),
            &[("content", "The first item, retitled"), ("priority", "1")],
        ),
        step(
            "ledger-comment",
            Verb::Sink,
            at("comment"),
            &[("item", "#1"), ("content", "A note on it.")],
        ),
        // A page of #1's comments (ledger #5496), under what reading the item needs.
        step(
            "ledger-comment",
            Verb::Source,
            at("comment"),
            &[("item", "#1"), ("limit", "1")],
        ),
        step(
            "ledger-decision",
            Verb::Sink,
            at("decision"),
            &[
                ("item", "#1"),
                ("content", "Stage the rollout"),
                ("decided-by", "urn:example:review-board"),
                ("decided-at", "2023-11-14T21:00:00Z"),
            ],
        ),
        // A hand-back and the session summary recorded on it (ledger #3022).
        step(
            "ledger-comment",
            Verb::Sink,
            at("comment"),
            &[
                ("item", "#1"),
                ("content", "Over to you."),
                ("handback", "true"),
            ],
        ),
        step(
            "ledger-item-sessions",
            Verb::Sink,
            at("item:1:sessions"),
            &[(
                "content",
                r#"{"session": "grants", "machineName": "m", "harness": "claude", "model": "x", "exitStatus": 0, "wallClockMs": 5}"#,
            )],
        ),
        step(
            "ledger-item-sessions",
            Verb::Source,
            at("item:1:sessions"),
            &[],
        ),
        step("ledger-sessions", Verb::Source, at("sessions"), &[]),
        // The migration of ledger #3661, planned and then run: nothing to move here.
        step(
            "ledger-sessions",
            Verb::Sink,
            at("sessions"),
            &[("content", "plan")],
        ),
        step(
            "ledger-sessions",
            Verb::Sink,
            at("sessions"),
            &[("content", "move")],
        ),
        step(
            "ledger-label",
            Verb::Sink,
            at("label"),
            &[("item", "#1"), ("content", "rust")],
        ),
        step(
            "ledger-label",
            Verb::Delete,
            at("label"),
            &[("item", "#1"), ("content", "rust")],
        ),
        step(
            "ledger-item-about",
            Verb::Sink,
            at("item:1:about"),
            &[("content", "urn:agents:session:grants")],
        ),
        step(
            "ledger-item-about",
            Verb::Delete,
            at("item:1:about"),
            &[("content", "urn:agents:session:grants")],
        ),
        step(
            "ledger-link",
            Verb::Sink,
            at("link"),
            &[("item", "#1"), ("content", "#2"), ("type", "blocks")],
        ),
        step(
            "ledger-link",
            Verb::Delete,
            at("link"),
            &[("item", "#1"), ("content", "#2"), ("type", "blocks")],
        ),
        step(
            "ledger-claim",
            Verb::Sink,
            at("claim"),
            &[("item", "#1"), ("content", "session-a"), ("lease", "30m")],
        ),
        // The claim queue (ledger #4455): a place behind the holder, read, and left.
        step(
            "ledger-wait",
            Verb::Sink,
            at("wait:item:1"),
            &[("content", "session-b"), ("poll", "2m")],
        ),
        step("ledger-wait", Verb::Source, at("wait:item:1"), &[]),
        step(
            "ledger-wait",
            Verb::Delete,
            at("wait:item:1"),
            &[("from", "session-b")],
        ),
        // The epoch check (ledger #3205), a read: the claim above was epoch 1.
        step(
            "ledger-claim",
            Verb::Source,
            at("claim"),
            &[("item", "#1"), ("epoch", "1")],
        ),
        // A dispatch note to that claim (ledger #3718) needs a principal, so the script's one
        // sends it under the write grant; the holder reads the notes under the published list.
        importer_step(
            "ledger-note",
            Verb::Sink,
            at("note"),
            &[("item", "#1"), ("epoch", "1"), ("content", "Rebase first.")],
        ),
        step(
            "ledger-item-notes",
            Verb::Source,
            at("item:1:notes"),
            &[("epoch", "1")],
        ),
        // A checkpoint by that claim's holder (ledger #5456), and the next one's read of it.
        step(
            "ledger-checkpoint",
            Verb::Sink,
            at("checkpoint"),
            &[
                ("item", "#1"),
                ("epoch", "1"),
                (
                    "content",
                    r#"{"by": "agent", "status": "Half done.", "work": "none", "next": "Finish it."}"#,
                ),
            ],
        ),
        step(
            "ledger-item-checkpoint",
            Verb::Source,
            at("item:1:checkpoint"),
            &[],
        ),
        step("ledger-claim", Verb::Delete, at("claim"), &[("item", "#1")]),
        // The flight seams (ledger #775): a state read and a real transition, and the three
        // assertions a loop checks after a step — all under the same grant list.
        step(
            "ledger-item-state",
            Verb::Sink,
            at("item:1:state"),
            &[("from", "filed"), ("to", "queued")],
        ),
        step("ledger-item-state", Verb::Source, at("item:1:state"), &[]),
        step(
            "ledger-item-state-is",
            Verb::Exists,
            at("item:1:state:queued"),
            &[],
        ),
        step(
            "ledger-item-holder-is",
            Verb::Exists,
            at("item:1:holder:none"),
            &[],
        ),
        step("ledger-item-closed", Verb::Exists, at("item:1:closed"), &[]),
        step(
            "ledger-item-history",
            Verb::Source,
            at("item:1:history"),
            &[],
        ),
        // An item's earlier versions (ledger #5754): #1 was retitled above.
        step(
            "ledger-item-versions",
            Verb::Source,
            at("item:1:version"),
            &[],
        ),
        step(
            "ledger-item-version",
            Verb::Source,
            at(&format!("item:1:version:id:{}", RETITLE_VERSION)),
            &[],
        ),
        step(
            "ledger-item-version",
            Verb::Exists,
            at(&format!("item:1:version:id:{}", RETITLE_VERSION)),
            &[],
        ),
        step(
            "ledger-item-version",
            Verb::Delete,
            at(&format!("item:1:version:id:{}", RETITLE_VERSION)),
            &[],
        ),
        step(
            "ledger-item-versions",
            Verb::Delete,
            at("item:1:version"),
            &[],
        ),
        importer_step(
            "ledger-history",
            Verb::Sink,
            at("history"),
            &[
                ("item", "#1"),
                (
                    "content",
                    "<urn:grants:event:1> a <https://ikigai-rs.dev/ns/ledger#EditEvent> ; \
                     <http://purl.org/dc/terms/created> \
                     \"2026-09-15T00:00:05Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime> ; \
                     <https://ikigai-rs.dev/ns/ledger#editKind> \"defer\" .",
                ),
            ],
        ),
        step(
            "ledger-defer",
            Verb::Sink,
            at("defer"),
            &[("item", "#1"), ("content", "not this quarter")],
        ),
        // The revisit date of the deferred #1 (ledger #4935): read under read:, written and
        // removed under write:.
        step(
            "ledger-revisit",
            Verb::Sink,
            at("item:1:revisit"),
            &[("content", "2026-12-20")],
        ),
        step("ledger-revisit", Verb::Source, at("item:1:revisit"), &[]),
        step("ledger-revisit", Verb::Delete, at("item:1:revisit"), &[]),
        step("ledger-defer", Verb::Delete, at("defer"), &[("item", "#1")]),
        step(
            "ledger-close",
            Verb::Sink,
            at("close"),
            &[
                ("item", "#1"),
                ("reason", "done"),
                ("content", "Finished it."),
            ],
        ),
        step(
            "ledger-backfill-closed-at",
            Verb::Sink,
            at("backfill-closed-at"),
            &[("content", "#1")],
        ),
        step("ledger-reopen", Verb::Sink, at("reopen"), &[("item", "#1")]),
        step("ledger-next", Verb::Source, at("next"), &[]),
        step("ledger-doctor", Verb::Source, at("doctor"), &[]),
        step("ledger-stalled", Verb::Source, at("stalled"), &[]),
        step("ledger-lapse", Verb::Sink, at("lapse"), &[]),
        step("ledger-sweep-replays", Verb::Sink, at("sweep-replays"), &[]),
        step("ledger-offers", Verb::Sink, at("offers"), &[]),
        // The two ledger-less resources. `ledgers` is the one that must not need a broad
        // grant either: it answers what this capability may read, from what it holds.
        step(
            "ledger-ledgers",
            Verb::Source,
            "urn:iki:ledger:ledgers".to_string(),
            &[],
        ),
        step(
            "ledger-policy",
            Verb::Source,
            "urn:iki:ledger:policy:leverage".to_string(),
            &[],
        ),
        step(
            "ledger-policy",
            Verb::Exists,
            "urn:iki:ledger:policy:leverage".to_string(),
            &[],
        ),
        step(
            "ledger-lifecycle",
            Verb::Source,
            "urn:iki:ledger:lifecycle:kata-flight".to_string(),
            &[],
        ),
        step(
            "ledger-lifecycle",
            Verb::Exists,
            "urn:iki:ledger:lifecycle:kata-flight".to_string(),
            &[],
        ),
        // Last, because they destroy what the rest acted on. Both need the graveyard's
        // write grant as well as the graph's — the row of the README's table an operator
        // is likeliest to get wrong.
        step(
            "ledger-item",
            Verb::Delete,
            at("item:2"),
            &[("reason", "filed by mistake")],
        ),
        step(
            "ledger-append",
            Verb::Sink,
            at("append"),
            &[("content", "Filed in the wrong ledger")],
        ),
        step(
            "ledger-purge",
            Verb::Delete,
            at("purge"),
            &[("content", "#3"), ("reason", "wrong ledger")],
        ),
        // ★ And the purge of an item that is NOT live: #2 was deleted above, so this one is
        // found through its tombstone and destroys what the delete archived — the path that
        // reads the graveyard, and therefore the one that needs the eighth token.
        step(
            "ledger-purge",
            Verb::Delete,
            at("purge"),
            &[("content", "#2"), ("reason", "it held a secret")],
        ),
    ]
}

/// ★ **The test this arc exists for.** Every action this crate binds, exercised for real
/// under the ten tokens `README.md` tells an operator to issue — and under nothing else.
///
/// Before the fix this failed on `ledger-item Source`, with the store's denial naming
/// `urn:cap:store:read`: the one action whose contract asked for the whole dataset.
#[test]
fn the_published_grant_list_is_sufficient_for_every_action_this_crate_binds() {
    let bound = bound_actions();
    let script = script();

    // The coverage check runs FIRST and on its own, so a missing row is reported as a gap
    // in this file rather than as whatever the script happens to do without it.
    let scripted: BTreeSet<String> = script
        .iter()
        .map(|step| action(step.endpoint, step.verb))
        .collect();
    let unexercised: Vec<&String> = bound.difference(&scripted).collect();
    assert!(
        unexercised.is_empty(),
        "these actions are bound and never exercised under the published grant list — \
         add a step to `script()`, because an action tested only under root is an action \
         whose declared scopes nobody has checked: {unexercised:?}"
    );
    let stale: Vec<&String> = scripted.difference(&bound).collect();
    assert!(
        stale.is_empty(),
        "`script()` names actions this crate does not bind (a rename, or a verb that went \
         away): {stale:?}"
    );

    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space_with(
            SpaceConfig::default()
                .participants(PARTICIPANTS)
                .evidence_kinds(ikigai_ledger::condition::shipped_evidence_kinds()),
        )) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(TickingClock::default()));
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "INSERT DATA {{ GRAPH <{PARTICIPANTS}> {{ <{IMPORTER}> a \
                 <https://ikigai-rs.dev/ns/ledger#Importer> }} }}"
            ),
        )],
    );
    let caller = published_grants(LEDGER);
    let importer = Capability::scoped([
        format!("urn:cap:ledger:read:{LEDGER}"),
        format!("urn:cap:ledger:write:{LEDGER}"),
        format!("urn:cap:ledger:delete:{LEDGER}"),
        format!("urn:cap:ledger:purge:{LEDGER}"),
        graph_read(LEDGER),
        graph_write(LEDGER),
        graveyard_write(LEDGER),
        graveyard_read(LEDGER),
        format!("urn:cap:store:read:graph:{PARTICIPANTS}"),
    ])
    .with_principal(IMPORTER)
    .unwrap();
    for (n, step) in script.iter().enumerate() {
        let who = if step.importer { &importer } else { &caller };
        let answered = try_as(&kernel, who, step.verb, &step.iri, &step.args);
        assert!(
            answered.is_ok(),
            "step {n} ({} {}) is refused the published grant list: {answered:?}",
            action(step.endpoint, step.verb),
            step.iri,
        );
    }
}

/// ⚠ **The declaration itself, checked against the list — not only the run.**
///
/// The test above proves the ten tokens *work*; this one proves the contract *says* so,
/// which is the half a caller reads before it calls. An action declaring a scope outside
/// the published list is an over-declaration: the kernel's pre-check refuses it, selection
/// drops it from the manifold, and `urn:kernel:validate` reports it — all before `invoke`
/// runs, so no amount of correct enforcement inside makes up for it.
///
/// It is also the cheaper signal. The run needs a live store, an ordering and a fixture;
/// this needs the descriptions and a set.
#[test]
fn no_action_declares_a_scope_outside_the_published_grant_list() {
    let held = published_grants(LEDGER);
    let space = ikigai_ledger::space();
    let scope = Scope::empty();
    let mut over: Vec<String> = Vec::new();

    for entry in space
        .entries()
        .expect("an EndpointSpace enumerates its bindings")
    {
        let iri = Iri::parse(concrete(&entry.pattern)).expect("an expanded pattern is an IRI");
        let Resolution::Hit(resolved) = space.resolve(&Request::new(Verb::Meta, iri), &scope)
        else {
            panic!("`{}` does not resolve its own pattern", entry.endpoint);
        };
        for spec in resolved.endpoint.describe().action_specs() {
            for declared in &spec.requires {
                if !satisfies(&held, declared) {
                    over.push(format!(
                        "{} declares `{declared}`",
                        action(&entry.endpoint, spec.verb)
                    ));
                }
            }
        }
    }

    assert!(
        over.is_empty(),
        "the published grant list does not satisfy every declared scope — either the \
         declaration is too broad or `README.md`'s table is out of date, and one of the \
         two has to move: {over:?}"
    );
}

/// The kernel's own offer/enforce predicate, restated.
///
/// ⚠ **Restated because `ikigai_core::select::cap_satisfies` is `pub(crate)`.** The crate
/// that owns the rule will not lend it, so a module wanting to assert "this grant list
/// satisfies what I declare" has to keep a copy — and a copy of a predicate can drift in a
/// way a copy of a literal cannot. Reported upward; if core ever exports it, delete this
/// and call it.
///
/// A trailing `*` is the family form: `urn:cap:store:read:graph:*` is satisfied by holding
/// *any* grant under that prefix. Anything else is exact set membership, which is what
/// made the broad `urn:cap:store:read` unsatisfiable by a caller holding only per-graph
/// tokens — it has no `*`, so nothing but the literal token would do.
fn satisfies(capability: &Capability, declared: &str) -> bool {
    match declared.strip_suffix('*') {
        Some(prefix) => match capability.scopes() {
            None => true,
            Some(held) => held.iter().any(|s| s.starts_with(prefix)),
        },
        None => capability.allows(declared),
    }
}

/// Ledger #5112, under the grants an operator configures: `next`, which now starts its
/// readiness read from the open items, and the doctor's `priority-duplicate` check both
/// answer under the published grant list and under a worker's narrower one (read, claim,
/// comment and the graph's grants), and say the same as under root.
#[test]
fn next_and_the_priority_duplicate_check_answer_under_the_published_grants() {
    let kernel = kernel();
    let at = |what: &str| format!("urn:iki:ledger:{LEDGER}:{what}");
    sink(
        &kernel,
        &at("append"),
        &[("content", "urgent"), ("priority", "2")],
    );
    let doubled = sink(
        &kernel,
        &at("append"),
        &[("content", "doubled"), ("priority", "4")],
    );
    let iri = doubled.split_whitespace().nth(1).unwrap().to_string();
    // The out-of-band write the check exists for: a second priority beside the first.
    sink(
        &kernel,
        "urn:iki:store:update",
        &[(
            "content",
            &format!(
                "INSERT DATA {{ GRAPH <urn:iki:ledger:graph:{LEDGER}> {{ \
                 <{iri}> <https://ikigai-rs.dev/ns/ledger#priority> 1 }} }}"
            ),
        )],
    );
    let worker = Capability::scoped([
        format!("urn:cap:ledger:read:{LEDGER}"),
        format!("urn:cap:ledger:claim:{LEDGER}"),
        format!("urn:cap:ledger:comment:{LEDGER}"),
        graph_read(LEDGER),
        graph_write(LEDGER),
    ]);
    for (name, cap) in [("published", published_grants(LEDGER)), ("worker", worker)] {
        for args in [vec![], vec![("as", "application/json")]] {
            let next = try_as(&kernel, &cap, Verb::Source, &at("next"), &args)
                .unwrap_or_else(|e| panic!("{name}: next {args:?} was refused: {e}"));
            // the clock ticks between the two calls: compare all but the time of answering
            let undated = |text: &str| {
                text.lines()
                    .map(|l| match l.find("\"generated_at\":") {
                        Some(at) => format!("{}{}", &l[..at], &l[at + 40..]),
                        None => l.to_string(),
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                undated(&next),
                undated(&source(&kernel, &at("next"), &args)),
                "{name}: next {args:?}"
            );
        }
        let next = try_as(&kernel, &cap, Verb::Source, &at("next"), &[]).unwrap();
        assert!(
            next.starts_with(" 1. acme#2  open    priority 1 "),
            "{name}: #2 ranks by priority 1: {next}"
        );
        let doctor = try_as(&kernel, &cap, Verb::Source, &at("doctor"), &[])
            .unwrap_or_else(|e| panic!("{name}: the doctor was refused: {e}"));
        assert!(
            doctor.contains("priority-duplicate acme#2 holds 2 priorities (1 and 4)"),
            "{name}: {doctor}"
        );
    }
}
