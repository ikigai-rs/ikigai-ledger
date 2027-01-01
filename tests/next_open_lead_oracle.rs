//! **`next`'s readiness read starts from the open items** (ledger #5112), and answers exactly
//! as the read it replaced, which tested every item with `FILTER EXISTS`.
//!
//! `tests/fixtures/next_open_lead_oracle.txt` holds, for seeded random corpora (kinds, labels,
//! `blocks` within and across kinds and from another ledger, ready conditions, deferrals,
//! leases, claims, and a closed history several times the open queue, some of it blocking or
//! parenting open items) and for every filter, `limit=`, face and exclusion mode, the length
//! and FNV-1a hash of the answer main gave at 7351f3e, before the change. The questions are
//! asked under the narrow grants a worker holds, once as shipped and once with every filtered
//! call forced through the whole-ledger read, and must give the same bytes. Regenerate with
//! `ORACLE_WRITE=1` ONLY on a build with the old read.
//!
//! Ledger #5113 added seed 5113 (closed items with several labels, open items that also hold
//! `status closed`) and asks every question through the whole read once with each form of its
//! label read. The fixture's lines for that seed were written with `ORACLE_WRITE=1`, which
//! forces the old label read (`LabelRead::Scan`, every label in the graph); the lines for seed
//! 5112 did not change.
//!
//! Ledger #5179 replaces only the `parent` rows for both seeds with the forced whole-ledger
//! read. The undeclared argument previously left those answers unfiltered.

mod common;

use common::*;
use ikigai_core::{Capability, Clock, Fallback, Kernel, Space, Time};
use ikigai_ledger::model::{set_label_read_for_tests, LabelRead};
use ikigai_store::DurableStore;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const T0: u64 = 1_789_430_400_000;

/// A clock that stands still until the test moves it: a ledger that reads more to answer must
/// not answer differently. The corpus is built at `T0`; the questions are asked an hour later,
/// when the short leases have run out and the long ones have not.
struct Hand(Arc<AtomicU64>);
impl Clock for Hand {
    fn now(&self) -> Time {
        Time::from_millis(self.0.load(Ordering::SeqCst))
    }
}

fn frozen_kernel() -> (Kernel, Arc<AtomicU64>) {
    let now = Arc::new(AtomicU64::new(T0));
    let ledger = ikigai_ledger::space_with(
        ikigai_ledger::SpaceConfig::default()
            .evidence_kinds(ikigai_ledger::condition::shipped_evidence_kinds()),
    );
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ledger) as Arc<dyn Space>,
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(Hand(Arc::clone(&now))));
    (kernel, now)
}

const READY_ON_CHILDREN: &str = r#"@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix kind: <urn:iki:ledger:evidence-kind:name:> .
[] a ledger:Condition ; ledger:requires [
    rdfs:label "each child has a CI run" ;
    ledger:partyLink ledger:parent ;
    ledger:evidenceKind kind:github-actions-run
] ."#;
const ABOUTS: [&str; 2] = ["urn:example:target:alpha", "urn:example:target:beta"];

const KINDS: [&str; 3] = [
    "urn:example:ledger:Job",
    "urn:example:ledger:Finding",
    "urn:example:ledger:Task",
];
const LABELS: [&str; 4] = ["rust", "docs", "ops", "ui"];
const FIXTURE: &str = include_str!("fixtures/next_open_lead_oracle.txt");

struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

/// Item and condition IRIs end in a random suffix, new in each run: name them by their kind
/// alone.
fn steady(text: &str) -> String {
    // Keep the 0.27.8 oracle. Remove only the additive, well-formed
    // digest member pinned separately in faces.rs (ledger #5187).
    static DIGEST: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#","digest":"sha256:[0-9a-f]{64}""#).unwrap()
    });
    // `closed_at` likewise (ledger #5285), pinned in closed_at.rs: `next` lists open items, so
    // it is always null here, and any other value still fails the comparison.
    // `blocking` and `awaiting_at` likewise (ledger #5263), pinned in question.rs and faces.rs:
    // only a well-formed member is removed, so anything else still fails.
    static ADDED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#","blocking":[1-9][0-9]*|,"awaiting_at":"[0-9TZ:.-]+""#).unwrap()
    });
    let text = DIGEST.replace_all(text, "");
    let mut text = ADDED
        .replace_all(&text, "")
        .replace(r#","closed_at":null"#, "");
    for marker in [":item:", ":condition:ready:"] {
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find(marker) {
            let (head, tail) = rest.split_at(at + marker.len());
            out.push_str(head);
            out.push('~');
            rest = tail.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
        }
        out.push_str(rest);
        text = out;
    }
    text
}

fn corpus(seed: u64) -> Kernel {
    let (kernel, now) = frozen_kernel();
    let mut rng = Lcg(seed);
    let total = 70usize;
    let mut iris: Vec<String> = Vec::new();
    for i in 0..total {
        let kind = KINDS[rng.next(3) as usize];
        let mut labels: Vec<&str> = LABELS
            .iter()
            .copied()
            .filter(|_| rng.next(3) == 0)
            .collect();
        labels.sort();
        let labels = labels.join(",");
        let priority = rng.next(4).to_string();
        let title = format!("Item {i} of {}", kind.rsplit(':').next().unwrap());
        let mut args = vec![("kind", kind), ("priority", priority.as_str())];
        if !labels.is_empty() {
            args.push(("labels", labels.as_str()));
        }
        iris.push(append_iri(&kernel, &title, &args));
    }
    let n = |i: usize| format!("#{}", i + 1);
    // blocks run from a lower number to a higher one, so the graph is a DAG
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for _ in 0..60 {
        let a = rng.next(total as u64 - 1) as usize;
        let b = a + 1 + rng.next((total - a - 1) as u64) as usize;
        edges.push((a, b));
        sink(
            &kernel,
            "urn:iki:ledger:link",
            &[("item", &n(a)), ("content", &n(b)), ("type", "blocks")],
        );
    }
    // what an item is about, and umbrella items with children
    for i in 0..total {
        if rng.next(5) == 0 {
            sink(
                &kernel,
                &format!("urn:iki:ledger:item:{}", i + 1),
                &[("about", ABOUTS[rng.next(2) as usize])],
            );
        }
    }
    let path = |from: usize, to: usize| {
        let mut seen = vec![from];
        let mut at = 0;
        while at < seen.len() {
            for (a, b) in &edges {
                if *a == seen[at] && !seen.contains(b) {
                    seen.push(*b);
                }
            }
            at += 1;
        }
        seen.contains(&to)
    };
    let mut parents: Vec<usize> = Vec::new();
    for _ in 0..14 {
        let parent = rng.next(total as u64) as usize;
        let child = rng.next(total as u64) as usize;
        // a parent that waits on its child must not also be blocked through it
        if parent != child && !path(parent, child) && !path(child, parent) {
            sink(
                &kernel,
                "urn:iki:ledger:link",
                &[
                    ("item", &n(child)),
                    ("content", &n(parent)),
                    ("type", "parent"),
                ],
            );
            parents.push(parent);
        }
    }
    parents.sort_unstable();
    parents.dedup();
    // a ready condition on some parents: each waits for its open children
    for parent in parents.iter().step_by(2) {
        sink(
            &kernel,
            &format!("urn:iki:ledger:item:{}:condition", parent + 1),
            &[("when", "ready"), ("content", READY_ON_CHILDREN)],
        );
    }
    // blockers in another ledger, some of them closed again
    for k in 0..8usize {
        sink(
            &kernel,
            "urn:iki:ledger:other:append",
            &[("content", &format!("Elsewhere {k}"))],
        );
        let number = (k + 1).to_string();
        let target = rng.next(total as u64) as usize;
        sink(
            &kernel,
            "urn:iki:ledger:other:link",
            &[
                ("item", &number),
                ("content", &iris[target]),
                ("type", "blocks"),
            ],
        );
        if k % 3 == 0 {
            sink(&kernel, "urn:iki:ledger:other:close", &[("item", &number)]);
        }
    }
    for i in 0..total {
        match rng.next(9) {
            0 => {
                sink(&kernel, "urn:iki:ledger:defer", &[("item", &n(i))]);
            }
            1 => {
                // some leases run out before the questions are asked, some do not
                let lease = if rng.next(2) == 0 { "1m" } else { "2d" };
                sink(
                    &kernel,
                    "urn:iki:ledger:claim",
                    &[
                        ("item", &n(i)),
                        ("content", "worker-a"),
                        ("lease", lease),
                        ("early", "true"),
                    ],
                );
            }
            2..=4 => {
                sink(&kernel, "urn:iki:ledger:close", &[("item", &n(i))]);
            }
            _ => {}
        }
    }
    // a closed history three times the queue: items filed, linked to the open ones and closed
    for h in 0..3 * total {
        let kind = KINDS[rng.next(3) as usize];
        let priority = rng.next(4).to_string();
        let label = LABELS[rng.next(4) as usize];
        let old = append(
            &kernel,
            &format!("Old {h}"),
            &[
                ("kind", kind),
                ("priority", priority.as_str()),
                ("labels", label),
            ],
        );
        match rng.next(6) {
            0 => {
                sink(
                    &kernel,
                    "urn:iki:ledger:link",
                    &[
                        ("item", &old),
                        ("content", &n(rng.next(total as u64) as usize)),
                        ("type", "blocks"),
                    ],
                );
            }
            1 => {
                sink(
                    &kernel,
                    "urn:iki:ledger:link",
                    &[
                        ("item", &n(rng.next(total as u64) as usize)),
                        ("content", &old),
                        ("type", "parent"),
                    ],
                );
            }
            _ => {}
        }
        if rng.next(4) == 0 {
            sink(
                &kernel,
                "urn:iki:ledger:claim",
                &[
                    ("item", &old),
                    ("content", "worker-b"),
                    ("lease", "2d"),
                    ("early", "true"),
                ],
            );
        }
        sink(&kernel, "urn:iki:ledger:close", &[("item", &old)]);
    }
    if seed != 5112 {
        // Ledger #5113, after every draw the first seed makes, so its answers stand: closed
        // items with several labels, and open items that also hold `status closed` by a
        // hand edit, whose labels a read from the open items must still find.
        for h in 0..40usize {
            let mut labels: Vec<&str> = LABELS
                .iter()
                .copied()
                .filter(|_| rng.next(2) == 0)
                .collect();
            if labels.is_empty() {
                labels.push(LABELS[h % 4]);
            }
            let labels = labels.join(",");
            let old = append(
                &kernel,
                &format!("Older {h}"),
                &[("kind", KINDS[h % 3]), ("labels", labels.as_str())],
            );
            sink(&kernel, "urn:iki:ledger:close", &[("item", &old)]);
        }
        let graph = "urn:iki:ledger:graph:default";
        let ns = "https://ikigai-rs.dev/ns/ledger#";
        let both: String = iris
            .iter()
            .filter(|_| rng.next(6) == 0)
            .map(|iri| format!("<{iri}> <{ns}status> <{ns}closed> .\n"))
            .collect();
        sink(
            &kernel,
            "urn:iki:store:graph-update",
            &[
                ("graph", graph),
                (
                    "content",
                    &format!("INSERT DATA {{ GRAPH <{graph}> {{ {both} }} }}"),
                ),
            ],
        );
    }
    now.store(T0 + 3_600_000, Ordering::SeqCst);
    kernel
}

/// The narrow grants a worker holds, with the ledger's store grants.
fn worker() -> Capability {
    Capability::scoped(vec![
        "urn:cap:ledger:read:default".to_string(),
        "urn:cap:ledger:claim:default".to_string(),
        "urn:cap:ledger:comment:default".to_string(),
        graph_read("default"),
        graph_write("default"),
    ])
}

fn filters() -> Vec<Vec<(&'static str, &'static str)>> {
    let mut all = vec![vec![]];
    for kind in KINDS {
        all.push(vec![("kind", kind)]);
    }
    for label in LABELS {
        all.push(vec![("labels", label)]);
        all.push(vec![("without", label)]);
    }
    all.push(vec![("labels", "rust,docs")]);
    all.push(vec![("kind", KINDS[0]), ("labels", "ops")]);
    all.push(vec![("kind", KINDS[1]), ("without", "ui")]);
    all.push(vec![("text", "Item 1")]);
    for about in ABOUTS {
        all.push(vec![("about", about)]);
        all.push(vec![("about", about), ("kind", KINDS[2])]);
    }
    for parent in ["#3", "#12", "#30", "#41", "#55", "#62"] {
        all.push(vec![("parent", parent)]);
    }
    all.push(vec![("kind", "urn:example:ledger:Nothing")]);
    all
}

/// Every question, or with `whole`, the subset the whole-ledger read is asked again: each
/// filter, `limit=0`, the plain and JSON faces.
fn answers(kernel: &Kernel, seed: u64, whole: bool) -> Vec<(String, String)> {
    let cap = worker();
    let mut out = Vec::new();
    for filter in filters() {
        if whole && filter.is_empty() {
            continue;
        }
        let limits: &[&str] = if whole { &["0"] } else { &["0", "3"] };
        let faces: &[&str] = if whole {
            &["text/plain", "application/json"]
        } else {
            &["text/plain", "application/json", "omit"]
        };
        for limit in limits {
            for face in faces {
                // the exclusion modes change only the plain face's trailer and the JSON's
                // counts, not which rows are read: every mode on the plain face, one on JSON
                let modes: &[&str] = if *face == "text/plain" && !whole {
                    &["all", "count", "none"]
                } else {
                    &["all"]
                };
                for excluded in modes {
                    let mut args = filter.clone();
                    args.push(("limit", limit));
                    if *face == "omit" {
                        args.push(("as", "application/json"));
                        args.push(("omit", "body,comments,attribution"));
                    } else {
                        args.push(("as", face));
                    }
                    args.push(("excluded", *excluded));
                    let key =
                        format!("seed={seed} {filter:?} limit={limit} {face} excluded={excluded}");
                    let got = match try_as(
                        kernel,
                        &cap,
                        ikigai_core::Verb::Source,
                        "urn:iki:ledger:next",
                        &args,
                    ) {
                        Ok(text) => text,
                        Err(e) => format!("ERROR {e}"),
                    };
                    let got = steady(&got);
                    if let Ok(dir) = std::env::var("ORACLE_DUMP") {
                        std::fs::write(format!("{dir}/{}", out.len()), &got).unwrap();
                    }
                    out.push((key, format!("{} {:016x}", got.len(), fnv(&got))));
                }
            }
        }
    }
    out
}

const SEEDS: [u64; 2] = [5112, 5113];

/// Every form of the whole read's label read (ledger #5113), the shipped one among them.
const LABEL_READS: [LabelRead; 4] = [
    LabelRead::Scan,
    LabelRead::Join,
    LabelRead::Exists,
    LabelRead::Values,
];

/// ★ One corpus per seed, asked every question as shipped, then the subset again with every
/// filtered call forced through the whole-ledger read (cutoff 0), which also starts from the
/// open items. Both must answer what the fixture holds.
#[test]
fn every_face_answers_as_the_read_of_every_item_did() {
    let mut got = Vec::new();
    let mut whole = Vec::new();
    let mut forms = Vec::new();
    for seed in SEEDS {
        let kernel = corpus(seed);
        if std::env::var("ORACLE_WRITE").is_ok() {
            // The fixture is the old read's: every label in the graph, kept for the open items.
            ikigai_ledger::select::test_hooks::set_cutoff_for_tests(Some(0));
            set_label_read_for_tests(Some(LabelRead::Scan));
            got.extend(answers(&kernel, seed, false));
            set_label_read_for_tests(None);
            ikigai_ledger::select::test_hooks::set_cutoff_for_tests(None);
            continue;
        }
        got.extend(answers(&kernel, seed, false));
        ikigai_ledger::select::test_hooks::set_cutoff_for_tests(Some(0));
        whole.extend(answers(&kernel, seed, true));
        // Every question through the whole read, with each form of its label read.
        for form in LABEL_READS {
            set_label_read_for_tests(Some(form));
            forms.push((form, answers(&kernel, seed, false)));
        }
        set_label_read_for_tests(None);
        ikigai_ledger::select::test_hooks::set_cutoff_for_tests(None);
    }
    if std::env::var("ORACLE_WRITE").is_ok() {
        let text: String = got.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect();
        std::fs::write(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/next_open_lead_oracle.txt"
            ),
            text,
        )
        .unwrap();
        return;
    }
    let want: Vec<&str> = FIXTURE.lines().collect();
    assert_eq!(
        want.len(),
        got.len(),
        "the fixture and the questions differ"
    );
    for ((key, value), line) in got.iter().zip(&want) {
        assert_eq!(&format!("{key}\t{value}"), line);
    }
    let by_key: std::collections::BTreeMap<&str, &str> = want
        .iter()
        .filter_map(|line| line.split_once('\t'))
        .collect();
    for (form, answered) in &forms {
        for (key, value) in answered {
            assert_eq!(
                by_key.get(key.as_str()),
                Some(&value.as_str()),
                "whole read, labels read by {form:?}: {key}"
            );
        }
    }
    assert!(!whole.is_empty());
    for (key, value) in &whole {
        assert_eq!(
            by_key.get(key.as_str()),
            Some(&value.as_str()),
            "whole read: {key}"
        );
    }
}
