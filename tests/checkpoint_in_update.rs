//! The in-update halves of a checkpoint's rules (ledger #5456, third round).
//!
//! A checkpoint write checks the claim and the limit, then lists the item's checkpoints, then
//! writes. A change between the check and the list leaves the list whole and current, so only
//! the update's own clauses stop the write. These tests make that change from inside the
//! store request that lists, as `tests/write_after_delete.rs` does before its update, and
//! fail when either clause is gone.

mod common;

use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use common::*;
use futures::executor::block_on;
use ikigai_core::{
    ArgRef, Capability, Endpoint, Error, Fallback, Invocation, Iri, Kernel, Representation,
    Request, Resolution, Result, Scope, Space, Verb,
};
use ikigai_store::DurableStore;

const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

type Armed = Arc<Mutex<Option<Request>>>;

struct Interleave {
    inner: Arc<dyn Space>,
    kernel: Arc<OnceLock<Kernel>>,
    armed: Armed,
}

struct BeforeTheList {
    inner: Arc<dyn Endpoint>,
    kernel: Arc<OnceLock<Kernel>>,
    armed: Armed,
}

impl Space for Interleave {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let (kernel, armed) = (Arc::clone(&self.kernel), Arc::clone(&self.armed));
        self.inner
            .resolve(request, scope)
            .map_endpoint(move |inner| {
                Arc::new(BeforeTheList {
                    inner,
                    kernel,
                    armed,
                }) as Arc<dyn Endpoint>
            })
    }
}

#[async_trait]
impl Endpoint for BeforeTheList {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        // The read that lists the item's checkpoints, with their revisions and epochs.
        let listing = inv
            .inline_str("query")
            .map(|q| q.contains("SELECT ?cp ?revision ?at ?epoch"))
            .unwrap_or(false);
        if listing {
            let first = self.armed.lock().unwrap().take();
            if let Some(first) = first {
                let kernel = self.kernel.get().expect("the kernel is set");
                kernel.issue(first, &Capability::root()).await?;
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

fn interleaved() -> (Arc<OnceLock<Kernel>>, Armed) {
    let cell = Arc::new(OnceLock::new());
    let armed: Armed = Arc::new(Mutex::new(None));
    let store = Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>;
    let space = Fallback::new(vec![
        Arc::new(Interleave {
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
    (cell, armed)
}

fn request(verb: Verb, iri: &str, args: &[(&str, &str)]) -> Request {
    args.iter().fold(
        Request::new(verb, Iri::parse(iri).expect("a test IRI")),
        |r, (name, value)| r.with_arg(*name, ArgRef::Inline(value.as_bytes().to_vec())),
    )
}

const BODY: &str = r#"{"by":"agent","status":"Halfway.","next":"Finish it.","work":"none"}"#;

fn checkpoint(epoch: &str) -> Request {
    request(
        Verb::Sink,
        "urn:iki:ledger:checkpoint",
        &[("item", "#1"), ("epoch", epoch), ("content", BODY)],
    )
}

fn held(kernel: &Kernel) {
    sink(kernel, "urn:iki:ledger:append", &[("content", "An item")]);
    let said = sink(
        kernel,
        "urn:iki:ledger:claim",
        &[("item", "#1"), ("content", "worker-1"), ("lease", "30m")],
    );
    assert!(said.contains("epoch 1"), "{said}");
}

fn checkpoints(kernel: &Kernel) -> usize {
    let rows: serde_json::Value = serde_json::from_str(&select(
        kernel,
        &format!("SELECT ?c WHERE {{ GRAPH ?g {{ ?c a <{NS}Checkpoint> }} }}"),
    ))
    .expect("SPARQL JSON");
    rows["results"]["bindings"].as_array().unwrap().len()
}

/// The claim is released after the check and before the list: only the update's fence
/// stops the write.
#[test]
fn a_release_between_the_check_and_the_list_writes_nothing() {
    let (cell, armed) = interleaved();
    let kernel = cell.get().unwrap();
    held(kernel);
    *armed.lock().unwrap() = Some(request(
        Verb::Delete,
        "urn:iki:ledger:claim",
        &[("item", "#1"), ("content", "letting go")],
    ));
    let result = block_on(kernel.issue(checkpoint("1"), &Capability::root()));
    assert!(armed.lock().unwrap().is_none(), "the release ran");
    match result {
        Err(Error::Conflict(_)) => {}
        other => panic!("expected Conflict, got {other:?}"),
    }
    assert_eq!(checkpoints(kernel), 0);
}

/// The tenth checkpoint at the epoch lands after the check counted nine and before the list:
/// only the update's limit stops an eleventh.
#[test]
fn the_limit_holds_for_a_checkpoint_between_the_check_and_the_list() {
    let (cell, armed) = interleaved();
    let kernel = cell.get().unwrap();
    held(kernel);
    for _ in 0..9 {
        block_on(kernel.issue(checkpoint("1"), &Capability::root())).expect("within the limit");
    }
    *armed.lock().unwrap() = Some(checkpoint("1"));
    let result = block_on(kernel.issue(checkpoint("1"), &Capability::root()));
    assert!(armed.lock().unwrap().is_none(), "the tenth ran");
    match result {
        Err(Error::Conflict(said)) => assert!(said.contains("10 checkpoints"), "{said}"),
        other => panic!("expected Conflict, got {other:?}"),
    }
    assert_eq!(checkpoints(kernel), 10);
}
