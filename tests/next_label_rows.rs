//! Ledger #5113: an unfiltered `next` reads the labels of the open items only. The rows its
//! label read returns, counted at the store door in the style of `tests/read_cost.rs`, do not
//! grow when closed items with labels are added, as root and under the narrow published read
//! grant.
//!
//! Only the plain face is counted: it decides over the readiness read. The JSON face renders
//! every excluded item whole and reads full records of every open item instead
//! (`select::ready_full_at`, `model::load_open_items`), which still scans every label in the
//! graph; ledger #5113 did not change that read. Its answer (which carries `generated_at`) is
//! compared in `tests/next_open_lead_oracle.rs`.

mod common;

use common::*;
use ikigai_core::{
    ArgRef, Capability, Endpoint, EndpointSpace, Fallback, Invocation, Iri, Kernel, Representation,
    Request, Resolution, Scope, Space, Verb,
};
use ikigai_store::DurableStore;
use std::sync::{Arc, Mutex};

const NS: &str = "https://ikigai-rs.dev/ns/ledger#";

/// The rows each label read returned, in order.
type Rows = Arc<Mutex<Vec<usize>>>;

struct LabelRows(EndpointSpace, Rows);
struct LabelRowsEndpoint(Arc<dyn Endpoint>, Rows);
impl Space for LabelRows {
    fn resolve(&self, request: &Request, scope: &Scope) -> Resolution {
        let rows = self.1.clone();
        self.0
            .resolve(request, scope)
            .map_endpoint(move |inner| Arc::new(LabelRowsEndpoint(inner, rows)) as _)
    }
}
#[async_trait::async_trait]
impl Endpoint for LabelRowsEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> ikigai_core::Result<Representation> {
        let label_read = inv.request.target.as_str() == "urn:iki:store:graph-select"
            && inv.inline_str("query").is_ok_and(|q| {
                q.starts_with("SELECT ?item ?o WHERE") && q.contains(&format!("<{NS}label> ?o"))
            });
        let answer = self.0.invoke(inv).await?;
        if label_read {
            let json: serde_json::Value = serde_json::from_slice(&answer.bytes).unwrap();
            let rows = json["results"]["bindings"].as_array().unwrap().len();
            self.1.lock().unwrap().push(rows);
        }
        Ok(answer)
    }
    fn name(&self) -> &str {
        self.0.name()
    }
    fn describe(&self) -> ikigai_core::Description {
        self.0.describe()
    }
}

/// A kernel over `store` whose label reads are counted.
fn host(store: &DurableStore) -> (Kernel, Rows) {
    let rows = Rows::default();
    let kernel = Kernel::new(Arc::new(Fallback::new(vec![
        Arc::new(LabelRows(ikigai_store::space(store.clone()), rows.clone())),
        Arc::new(ikigai_ledger::space()),
    ])))
    .with_clock(Arc::new(ikigai_core::SystemClock));
    (kernel, rows)
}

/// A write to the ledger's graph that changes nothing `next` reads: the next read is cold.
fn touch(kernel: &Kernel, n: usize) {
    let g = "urn:iki:ledger:graph:default";
    sink(
        kernel,
        "urn:iki:store:graph-update",
        &[
            ("graph", g),
            (
                "content",
                &format!("INSERT DATA {{ GRAPH <{g}> {{ <urn:test:touch> <urn:test:n> {n} }} }}"),
            ),
        ],
    );
}

/// The published read grant on `default`: a caller the store bounds, unlike root.
fn reader() -> Capability {
    Capability::scoped([
        "urn:cap:ledger:read:default".to_string(),
        graph_read("default"),
    ])
}

/// A cold `next` with no filter: its answer and the rows of each label read.
fn next(
    kernel: &Kernel,
    rows: &Rows,
    cap: &Capability,
    json: bool,
    n: usize,
) -> (String, Vec<usize>) {
    touch(kernel, n);
    rows.lock().unwrap().clear();
    let mut request = Request::new(Verb::Source, Iri::parse("urn:iki:ledger:next").unwrap());
    if json {
        request = request.with_arg("as", ArgRef::Inline(b"application/json".to_vec()));
    }
    let answer = futures::executor::block_on(kernel.issue(request, cap)).unwrap();
    let rows = rows.lock().unwrap().clone();
    (String::from_utf8(answer.bytes.to_vec()).unwrap(), rows)
}

#[test]
fn closed_items_with_labels_add_no_label_rows() {
    let store = DurableStore::in_memory().unwrap();
    let (kernel, rows) = host(&store);
    // Six open items: three labels, two, one, none, two, one.
    for labels in ["rust,docs,ops", "ui,docs", "ops", "", "rust,ui", "docs"] {
        let mut args = vec![];
        if !labels.is_empty() {
            args.push(("labels", labels));
        }
        append(&kernel, "Open work", &args);
    }
    let open_labels = 9;
    let mut n = 0;
    let mut before = Vec::new();
    for cap in [Capability::root(), reader()] {
        for json in [false, true] {
            n += 1;
            let (answer, read) = next(&kernel, &rows, &cap, json, n);
            if !json {
                assert_eq!(read, vec![open_labels], "label rows");
                before.push(answer);
            }
        }
    }
    // Twenty closed items with labels, four labels each.
    for k in 0..20 {
        let id = append(
            &kernel,
            &format!("Done {k}"),
            &[("labels", "rust,docs,ops,ui")],
        );
        sink(&kernel, "urn:iki:ledger:close", &[("item", &id)]);
    }
    let mut after = Vec::new();
    for cap in [Capability::root(), reader()] {
        for json in [false, true] {
            n += 1;
            let (answer, read) = next(&kernel, &rows, &cap, json, n);
            if !json {
                assert_eq!(read, vec![open_labels], "closed items' labels were read");
                after.push(answer);
            }
        }
    }
    assert_eq!(before, after, "closing other items changed the answer");
}
