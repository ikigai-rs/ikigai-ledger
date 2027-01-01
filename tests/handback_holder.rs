//! **Only the claim's holder or a dispatcher hands an item back or takes a hand-back off**
//! (ledger #5704).
//!
//! Until this suite the comment grant was enough for `comment handback=true` and
//! `comment rejects=true`: any worker could put any item in front of its dispatcher, or take
//! another worker's evidence off it. Now, under the published worker grant:
//!
//! - `handback=true` needs the item's claim, by the rule `release` has ("a claim taken as a
//!   principal is that principal's"), or to have been the last to hold it while nobody else
//!   has claimed it since (a lapsed lease, a release just before reporting);
//! - `rejects=true` takes off only the caller's own hand-back, and the item keeps awaiting its
//!   dispatcher while another stands;
//! - the dispatcher (`close` or `write`) does both, as before;
//! - the check is a clause of the write, so a takeover racing the hand-back wins, and a keyed
//!   replay of an accepted hand-back answers as it did.
//!
//! Every scenario runs on the default ledger and on a named one.

mod common;

use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use common::*;
use ikigai_core::{
    ArgRef, Capability, Endpoint, Error, Fallback, Invocation, Iri, Kernel, Representation,
    Request, Resolution, Scope, Space, Verb,
};
use ikigai_store::DurableStore;
use serde_json::Value;

const A: &str = "urn:iki:gonk:client:aaaa";
const B: &str = "urn:iki:gonk:client:bbbb";
const D: &str = "urn:iki:gonk:passkey:dispatcher";

/// The ledgers every scenario runs on: the default one and a named one.
const LEDGERS: [&str; 2] = ["default", "acme"];

fn at(ledger: &str, resource: &str) -> String {
    if ledger == "default" {
        format!("urn:iki:ledger:{resource}")
    } else {
        format!("urn:iki:ledger:{ledger}:{resource}")
    }
}

/// The worker grant `README.md` publishes, line by line, plus `extra` verbs.
fn grant(ledger: &str, extra: &[&str]) -> Capability {
    let mut scopes: Vec<String> = ["read", "claim", "comment", "session"]
        .iter()
        .chain(extra)
        .map(|verb| format!("urn:cap:ledger:{verb}:{ledger}"))
        .collect();
    scopes.push(graph_read(ledger));
    scopes.push(graph_write(ledger));
    scopes.push(session_read(ledger));
    scopes.push(session_write(ledger));
    Capability::scoped(scopes)
}

/// A worker under the published worker grant, acting as `principal`.
fn worker(ledger: &str, principal: &str) -> Capability {
    grant(ledger, &[]).with_principal(principal).unwrap()
}

/// The published dispatcher grant: the worker grant and `close`.
fn dispatcher(ledger: &str) -> Capability {
    grant(ledger, &["close"]).with_principal(D).unwrap()
}

fn with_item(kernel: Kernel, ledger: &str) -> Kernel {
    sink(
        &kernel,
        &at(ledger, "append"),
        &[("content", "Fix the widget")],
    );
    kernel
}

fn claim(kernel: &Kernel, ledger: &str, who: &str, holder: &str, lease: &str) {
    try_as(
        kernel,
        &worker(ledger, who),
        Verb::Sink,
        &at(ledger, "claim"),
        &[("item", "1"), ("content", holder), ("lease", lease)],
    )
    .unwrap_or_else(|e| panic!("{holder} claims: {e}"));
}

fn take_over(kernel: &Kernel, ledger: &str, who: &str, holder: &str, from: &str) {
    try_as(
        kernel,
        &worker(ledger, who),
        Verb::Sink,
        &at(ledger, "claim"),
        &[
            ("item", "1"),
            ("content", holder),
            ("takeover", "true"),
            ("from", from),
        ],
    )
    .unwrap_or_else(|e| panic!("{holder} takes over: {e}"));
}

fn release(kernel: &Kernel, ledger: &str, who: &str) {
    try_as(
        kernel,
        &worker(ledger, who),
        Verb::Delete,
        &at(ledger, "claim"),
        &[("item", "1")],
    )
    .unwrap_or_else(|e| panic!("{who} releases: {e}"));
}

fn comment(
    kernel: &Kernel,
    ledger: &str,
    who: &Capability,
    args: &[(&str, &str)],
) -> Result<String, Error> {
    let mut all = vec![("item", "1")];
    all.extend_from_slice(args);
    try_as(kernel, who, Verb::Sink, &at(ledger, "comment"), &all)
}

fn hand_back(kernel: &Kernel, ledger: &str, who: &Capability) -> Result<String, Error> {
    comment(
        kernel,
        ledger,
        who,
        &[("content", "PR is up, CI green"), ("handback", "true")],
    )
}

fn reject(kernel: &Kernel, ledger: &str, who: &Capability) -> Result<String, Error> {
    comment(
        kernel,
        ledger,
        who,
        &[("content", "Not this one"), ("rejects", "true")],
    )
}

fn item_json(kernel: &Kernel, ledger: &str) -> Value {
    let view = source(kernel, &at(ledger, "item:1"), &[("as", "application/json")]);
    serde_json::from_str(&view).expect("JSON")
}

fn awaiting(kernel: &Kernel, ledger: &str) -> Value {
    item_json(kernel, ledger)["item"]["awaiting"].clone()
}

fn comments(kernel: &Kernel, ledger: &str) -> Vec<Value> {
    item_json(kernel, ledger)["item"]["comments"]
        .as_array()
        .expect("comments")
        .clone()
}

/// How many comments are on the item and how many triples are in the ledger's graph: a
/// refusal changes neither.
fn footprint(kernel: &Kernel, ledger: &str) -> (usize, String) {
    let graph = format!("urn:iki:ledger:graph:{ledger}");
    let count = select(
        kernel,
        &format!("SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }}"),
    );
    (comments(kernel, ledger).len(), count)
}

/// A refusal of the kind `release` gives for another's claim, naming the item, who may, and
/// what to do instead.
fn refused(result: Result<String, Error>, ledger: &str, instead: &str) -> String {
    match result {
        Err(Error::Denied(message)) => {
            let message = message.to_string();
            let item = if ledger == "default" {
                "#1".to_string()
            } else {
                format!("{ledger}#1")
            };
            assert!(message.starts_with(&item), "{message}");
            assert!(message.contains("dispatcher holding"), "{message}");
            assert!(
                message.contains(&format!("urn:cap:ledger:close:{ledger}")),
                "{message}"
            );
            assert!(message.contains("Nothing was written"), "{message}");
            assert!(message.contains(instead), "{message}");
            message
        }
        other => panic!("expected Denied, got {other:?}"),
    }
}

const CLAIM_INSTEAD: &str = "Claim the item first, or comment without `handback=true`";
const REJECT_INSTEAD: &str = "Comment without `rejects=true`";

/// ★ The holder hands back; a worker that never held the item is refused, and nothing is
/// written, the comment included. An ordinary comment still needs no claim.
#[test]
fn a_holder_hands_back_and_a_stranger_is_refused() {
    for ledger in LEDGERS {
        let kernel = with_item(kernel(), ledger);
        // Nobody has ever claimed it: refused.
        let before = footprint(&kernel, ledger);
        let said = refused(
            hand_back(&kernel, ledger, &worker(ledger, B)),
            ledger,
            CLAIM_INSTEAD,
        );
        assert!(said.contains("is not claimed"), "{said}");
        assert_eq!(footprint(&kernel, ledger), before);

        claim(&kernel, ledger, A, "worker-1", "1h");
        let before = footprint(&kernel, ledger);
        let said = refused(
            hand_back(&kernel, ledger, &worker(ledger, B)),
            ledger,
            CLAIM_INSTEAD,
        );
        assert!(said.contains("is held by worker-1"), "{said}");
        assert!(
            said.contains(&format!("(this capability acts as `{B}`)")),
            "{said}"
        );
        assert_eq!(footprint(&kernel, ledger), before);
        assert!(awaiting(&kernel, ledger).is_null());

        // An ordinary comment from the same caller needs no claim.
        comment(
            &kernel,
            ledger,
            &worker(ledger, B),
            &[("content", "A note")],
        )
        .expect("an ordinary comment");

        let answer = hand_back(&kernel, ledger, &worker(ledger, A)).expect("the holder");
        assert!(
            answer.trim_end().ends_with("awaiting-dispatcher"),
            "{answer}"
        );
        assert_eq!(awaiting(&kernel, ledger), "dispatcher");
    }
}

/// A holder whose lease lapsed, and one that released just before reporting, still hand back:
/// its work is real. Once someone else claims, they are refused.
#[test]
fn a_lapsed_or_released_holder_hands_back_until_someone_else_claims() {
    for ledger in LEDGERS {
        // Lapsed: a one-second lease on a clock that ticks a second per read.
        let kernel = with_item(kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1s");
        let item = item_json(&kernel, ledger);
        assert!(item["item"]["claim"]["expires"].is_string(), "{item}");
        hand_back(&kernel, ledger, &worker(ledger, A)).expect("a lapsed holder");
        assert_eq!(awaiting(&kernel, ledger), "dispatcher");

        // Lapsed, then taken over: refused.
        let kernel = with_item(self::kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1s");
        take_over(&kernel, ledger, B, "worker-2", "worker-1");
        let before = footprint(&kernel, ledger);
        refused(
            hand_back(&kernel, ledger, &worker(ledger, A)),
            ledger,
            CLAIM_INSTEAD,
        );
        assert_eq!(footprint(&kernel, ledger), before);
        hand_back(&kernel, ledger, &worker(ledger, B)).expect("the one who took it over");

        // Released just before reporting.
        let kernel = with_item(self::kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1h");
        release(&kernel, ledger, A);
        hand_back(&kernel, ledger, &worker(ledger, A)).expect("a just-released holder");
        assert_eq!(awaiting(&kernel, ledger), "dispatcher");

        // Released, then someone else claimed and released too: the last holder is B.
        let kernel = with_item(self::kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1h");
        release(&kernel, ledger, A);
        claim(&kernel, ledger, B, "worker-2", "1h");
        release(&kernel, ledger, B);
        let before = footprint(&kernel, ledger);
        let said = refused(
            hand_back(&kernel, ledger, &worker(ledger, A)),
            ledger,
            CLAIM_INSTEAD,
        );
        assert!(said.contains("was not its last holder"), "{said}");
        assert_eq!(footprint(&kernel, ledger), before);
        hand_back(&kernel, ledger, &worker(ledger, B)).expect("the last holder");

        // Released, then claimed by someone else who still holds it.
        let kernel = with_item(self::kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1h");
        release(&kernel, ledger, A);
        claim(&kernel, ledger, B, "worker-2", "1h");
        refused(
            hand_back(&kernel, ledger, &worker(ledger, A)),
            ledger,
            CLAIM_INSTEAD,
        );
    }
}

/// The maker of a hand-back takes it off; another worker is refused; a dispatcher clears any.
/// With two standing, a worker takes off only its own and the item keeps awaiting.
#[test]
fn only_the_maker_or_a_dispatcher_takes_a_hand_back_off() {
    for ledger in LEDGERS {
        let kernel = with_item(kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1h");
        hand_back(&kernel, ledger, &worker(ledger, A)).unwrap();
        let before = footprint(&kernel, ledger);
        refused(
            reject(&kernel, ledger, &worker(ledger, B)),
            ledger,
            REJECT_INSTEAD,
        );
        assert_eq!(footprint(&kernel, ledger), before);
        assert_eq!(awaiting(&kernel, ledger), "dispatcher");
        let answer = reject(&kernel, ledger, &worker(ledger, A)).expect("its maker");
        assert!(answer.trim_end().ends_with("cleared-awaiting"), "{answer}");
        assert!(awaiting(&kernel, ledger).is_null());
        // Nothing stands now: a second reject from the maker is refused too.
        refused(
            reject(&kernel, ledger, &worker(ledger, A)),
            ledger,
            REJECT_INSTEAD,
        );

        // Two stand: A's, then B's after A released and B claimed.
        let kernel = with_item(self::kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1h");
        hand_back(&kernel, ledger, &worker(ledger, A)).unwrap();
        release(&kernel, ledger, A);
        claim(&kernel, ledger, B, "worker-2", "1h");
        hand_back(&kernel, ledger, &worker(ledger, B)).unwrap();
        let json = comment(
            &kernel,
            ledger,
            &worker(ledger, A),
            &[
                ("content", "Mine was wrong"),
                ("rejects", "true"),
                ("as", "application/json"),
            ],
        )
        .expect("A takes its own off");
        let answer: Value = serde_json::from_str(&json).unwrap();
        let rejected = answer["comment"]["rejects"].as_array().expect("rejects");
        assert_eq!(rejected.len(), 1, "{json}");
        // The item still awaits its dispatcher, so the answer never says it was cleared.
        assert!(answer["handback"].is_null(), "{json}");
        assert_eq!(
            awaiting(&kernel, ledger),
            "dispatcher",
            "B's hand-back still stands"
        );
        let standing: Vec<Value> = comments(&kernel, ledger)
            .into_iter()
            .filter(|c| c["attribution"]["committer"] == B && c["text"] == "PR is up, CI green")
            .collect();
        assert_eq!(standing.len(), 1);
        assert_ne!(rejected[0], standing[0]["id"], "{json}");
        let answer = reject(&kernel, ledger, &worker(ledger, B)).expect("B takes its own off");
        assert!(answer.trim_end().ends_with(" cleared-awaiting"), "{answer}");
        assert!(awaiting(&kernel, ledger).is_null());

        // The same in plain words.
        let kernel = with_item(self::kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1h");
        hand_back(&kernel, ledger, &worker(ledger, A)).unwrap();
        release(&kernel, ledger, A);
        claim(&kernel, ledger, B, "worker-2", "1h");
        hand_back(&kernel, ledger, &worker(ledger, B)).unwrap();
        let answer = reject(&kernel, ledger, &worker(ledger, A)).expect("A takes its own off");
        assert!(
            answer.trim_end().ends_with(" own-hand-back-taken-off"),
            "{answer}"
        );
        assert_eq!(awaiting(&kernel, ledger), "dispatcher");

        // A dispatcher clears any, with rejects=true or with any comment.
        let kernel = with_item(self::kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1h");
        hand_back(&kernel, ledger, &worker(ledger, A)).unwrap();
        reject(&kernel, ledger, &dispatcher(ledger)).expect("a dispatcher");
        assert!(awaiting(&kernel, ledger).is_null());
        hand_back(&kernel, ledger, &worker(ledger, A)).unwrap();
        comment(
            &kernel,
            ledger,
            &dispatcher(ledger),
            &[("content", "Checked")],
        )
        .unwrap();
        assert!(awaiting(&kernel, ledger).is_null());
        // And hands back an item it never claimed.
        hand_back(&kernel, ledger, &dispatcher(ledger)).expect("a dispatcher hands back");
        assert_eq!(awaiting(&kernel, ledger), "dispatcher");
    }
}

/// Wraps the store so that, right before the hand-back's update reaches it, B takes the item
/// over: the interleaving two concurrent requests produce, forced.
/// For a `rejects=true`, B hands back in its place.
struct Interleave {
    store: Arc<dyn Space>,
    kernel: Arc<OnceLock<Kernel>>,
    armed: Arc<Mutex<Option<String>>>,
}

struct BeforeTheHandback {
    endpoint: Arc<dyn Endpoint>,
    kernel: Arc<OnceLock<Kernel>>,
    armed: Arc<Mutex<Option<String>>>,
}

impl Space for Interleave {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let kernel = Arc::clone(&self.kernel);
        let armed = Arc::clone(&self.armed);
        self.store
            .resolve(request, scope)
            .map_endpoint(move |endpoint| {
                Arc::new(BeforeTheHandback {
                    endpoint,
                    kernel,
                    armed,
                }) as Arc<dyn Endpoint>
            })
    }
}

fn request(verb: Verb, iri: &str, args: &[(&str, &str)]) -> Request {
    args.iter().fold(
        Request::new(verb, Iri::parse(iri).expect("an IRI")),
        |request, (name, value)| request.with_arg(*name, ArgRef::Inline(value.as_bytes().to_vec())),
    )
}

#[async_trait]
impl Endpoint for BeforeTheHandback {
    async fn invoke(&self, inv: &Invocation<'_>) -> ikigai_core::Result<Representation> {
        let the_handback = inv.request.target.as_str() == "urn:iki:store:graph-update"
            && inv
                .inline_str("content")
                .map(|u| u.contains("handBack> true") || u.contains("Not this one"))
                .unwrap_or(false);
        let ledger = if the_handback {
            self.armed.lock().unwrap().take()
        } else {
            None
        };
        let rejecting = inv
            .inline_str("content")
            .map(|u| u.contains("Not this one"))
            .unwrap_or(false);
        if let (Some(ledger), true) = (&ledger, rejecting) {
            let kernel = self.kernel.get().expect("the race kernel");
            kernel
                .issue(
                    request(
                        Verb::Sink,
                        &at(ledger, "comment"),
                        &[("item", "1"), ("content", "B's work"), ("handback", "true")],
                    ),
                    &worker(ledger, B),
                )
                .await
                .unwrap_or_else(|e| panic!("B hands back between the read and the write: {e}"));
        } else if let Some(ledger) = ledger.as_deref().and_then(|l| l.strip_prefix("gone ")) {
            // B claims and releases: nobody holds the item, and A is not its last holder.
            let kernel = self.kernel.get().expect("the race kernel");
            let claim = at(ledger, "claim");
            for (verb, args) in [
                (Verb::Sink, vec![("item", "1"), ("content", "worker-2")]),
                (Verb::Delete, vec![("item", "1")]),
            ] {
                kernel
                    .issue(request(verb, &claim, &args), &worker(ledger, B))
                    .await
                    .unwrap_or_else(|e| panic!("B between the read and the write: {e}"));
            }
        } else if let Some(ledger) = ledger {
            let kernel = self.kernel.get().expect("the race kernel");
            kernel
                .issue(
                    request(
                        Verb::Sink,
                        &at(&ledger, "claim"),
                        &[
                            ("item", "1"),
                            ("content", "worker-2"),
                            ("takeover", "true"),
                            ("from", "worker-1"),
                        ],
                    ),
                    &worker(&ledger, B),
                )
                .await
                .unwrap_or_else(|e| panic!("the takeover between the read and the write: {e}"));
        }
        self.endpoint.invoke(inv).await
    }

    fn name(&self) -> &str {
        self.endpoint.name()
    }

    fn describe(&self) -> ikigai_core::Description {
        self.endpoint.describe()
    }
}

fn racing(ledger: &str) -> (Arc<OnceLock<Kernel>>, Arc<Mutex<Option<String>>>) {
    let armed = Arc::new(Mutex::new(None));
    let cell = Arc::new(OnceLock::new());
    let store = Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(Interleave {
            store,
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
    sink(
        kernel,
        &at(ledger, "append"),
        &[("content", "Fix the widget")],
    );
    (cell, armed)
}

/// ★ A takeover that lands between the hand-back's read and its write wins: the check is a
/// clause of the update, so neither the comment nor `awaiting` is written.
#[test]
fn a_takeover_racing_a_hand_back_wins() {
    for ledger in LEDGERS {
        let (cell, armed) = racing(ledger);
        let kernel = cell.get().unwrap();
        claim(kernel, ledger, A, "worker-1", "1s");
        let before = comments(kernel, ledger).len();
        *armed.lock().unwrap() = Some(ledger.to_string());
        let said = refused(
            hand_back(kernel, ledger, &worker(ledger, A)),
            ledger,
            CLAIM_INSTEAD,
        );
        assert!(armed.lock().unwrap().is_none(), "the takeover ran");
        assert!(said.contains("is held by worker-2"), "{said}");
        assert!(awaiting(kernel, ledger).is_null());
        // The takeover's own record is the only comment-like change: no hand-back landed.
        assert!(comments(kernel, ledger)
            .iter()
            .all(|c| c["text"] != "PR is up, CI green"));
        assert!(comments(kernel, ledger).len() >= before);
    }
}

/// ★ A released holder hands back while B claims and releases between the read and the write:
/// nobody holds the item, and B was the last to, so A's hand-back writes nothing.
#[test]
fn a_claim_come_and_gone_ends_the_last_holders_hand_back() {
    for ledger in LEDGERS {
        let (cell, armed) = racing(ledger);
        let kernel = cell.get().unwrap();
        claim(kernel, ledger, A, "worker-1", "1h");
        release(kernel, ledger, A);
        *armed.lock().unwrap() = Some(format!("gone {ledger}"));
        let said = refused(
            hand_back(kernel, ledger, &worker(ledger, A)),
            ledger,
            CLAIM_INSTEAD,
        );
        assert!(armed.lock().unwrap().is_none(), "B's claim ran");
        assert!(said.contains("was not its last holder"), "{said}");
        assert!(awaiting(kernel, ledger).is_null());
        assert!(comments(kernel, ledger)
            .iter()
            .all(|c| c["text"] != "PR is up, CI green"));
    }
}

/// ★ Another's hand-back that lands between the read and the write of a `rejects=true`: nothing
/// is written, the comment included, and sent again it takes off only the caller's own.
#[test]
fn a_hand_back_racing_a_reject_writes_nothing_and_says_so() {
    for ledger in LEDGERS {
        let (cell, armed) = racing(ledger);
        let kernel = cell.get().unwrap();
        claim(kernel, ledger, A, "worker-1", "1h");
        hand_back(kernel, ledger, &worker(ledger, A)).unwrap();
        release(kernel, ledger, A);
        claim(kernel, ledger, B, "worker-2", "1h");
        *armed.lock().unwrap() = Some(ledger.to_string());
        match reject(kernel, ledger, &worker(ledger, A)) {
            Err(Error::Conflict(said)) => assert!(said.contains("handed back again"), "{said}"),
            other => panic!("expected Conflict, got {other:?}"),
        }
        assert!(armed.lock().unwrap().is_none(), "B's hand-back ran");
        assert!(comments(kernel, ledger)
            .iter()
            .all(|c| c["text"] != "Not this one"));
        let answer = reject(kernel, ledger, &worker(ledger, A)).expect("sent again");
        assert!(
            answer.trim_end().ends_with(" own-hand-back-taken-off"),
            "{answer}"
        );
        assert_eq!(awaiting(kernel, ledger), "dispatcher");
    }
}

/// A keyed replay of an accepted hand-back answers as it did, whoever holds the claim now.
#[test]
fn a_keyed_hand_back_replayed_after_the_claim_moved_answers_as_it_did() {
    for ledger in LEDGERS {
        let kernel = with_item(kernel(), ledger);
        claim(&kernel, ledger, A, "worker-1", "1s");
        let args = [
            ("content", "PR is up, CI green"),
            ("handback", "true"),
            ("key", "urn:example:handback:1"),
        ];
        let first = comment(&kernel, ledger, &worker(ledger, A), &args).expect("first");
        assert!(first.trim_end().ends_with("awaiting-dispatcher"), "{first}");
        take_over(&kernel, ledger, B, "worker-2", "worker-1");
        let count = comments(&kernel, ledger).len();
        let again = comment(&kernel, ledger, &worker(ledger, A), &args).expect("the replay");
        assert!(again.trim_end().ends_with("existing"), "{again}");
        let iri = |answer: &str| answer.split(['(', ')']).nth(1).unwrap().to_string();
        assert_eq!(iri(&first), iri(&again));
        assert_eq!(comments(&kernel, ledger).len(), count);
    }
}
