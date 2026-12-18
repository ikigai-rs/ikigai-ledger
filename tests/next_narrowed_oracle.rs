//! **A narrowed `next` reads only what it can answer with** (ledger #5111). Its answers are
//! exactly the ones it gave when it read every open item first.
//!
//! `tests/fixtures/next_narrowed_oracle.txt` holds, for a seeded random corpus (kinds, labels,
//! `blocks` within and across kinds, deferrals, claims, leases, closed history) and for every
//! filter, `limit=`, face and exclusion mode, the length and FNV-1a hash of the answer 0.27.8
//! gave, which read every open item. The test asks the same questions under the narrow grants a
//! worker holds and demands the same bytes. Regenerate with `ORACLE_WRITE=1` ONLY on a build
//! that reads every open item.
//!
//! One behavior changed on purpose: a `blocks` cycle that reaches no admitted item no longer
//! refuses a narrowed `next` (`a_cycle_no_admitted_item_reaches_does_not_refuse`).

mod common;

use common::*;
use ikigai_core::{Capability, Clock, Fallback, Kernel, Space, Time};
use ikigai_store::DurableStore;
use std::sync::Arc;

/// A clock that never moves: a ledger that reads more to answer must not answer differently.
struct Frozen;
impl Clock for Frozen {
    fn now(&self) -> Time {
        Time::from_millis(1_789_430_400_000)
    }
}

fn frozen_kernel() -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(Frozen))
}

const KINDS: [&str; 3] = [
    "urn:example:ledger:Job",
    "urn:example:ledger:Finding",
    "urn:example:ledger:Task",
];
const LABELS: [&str; 4] = ["rust", "docs", "ops", "ui"];
const FIXTURE: &str = include_str!("fixtures/next_narrowed_oracle.txt");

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

/// Item IRIs end in a random suffix, new in each run: name them by their kind alone.
fn steady(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(":item:") {
        let (head, tail) = rest.split_at(at + ":item:".len());
        out.push_str(head);
        out.push('~');
        rest = tail.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    }
    out.push_str(rest);
    out
}

fn corpus(cycle: bool) -> Kernel {
    let kernel = frozen_kernel();
    let mut rng = Lcg(5111);
    let total = 70usize;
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
        append(&kernel, &title, &args);
    }
    let n = |i: usize| format!("#{}", i + 1);
    // blocks run from a lower number to a higher one, so the graph is a DAG
    for _ in 0..60 {
        let a = rng.next(total as u64 - 1) as usize;
        let b = a + 1 + rng.next((total - a - 1) as u64) as usize;
        sink(
            &kernel,
            "urn:iki:ledger:link",
            &[("item", &n(a)), ("content", &n(b)), ("type", "blocks")],
        );
    }
    for i in 0..total {
        match rng.next(9) {
            0 => {
                sink(&kernel, "urn:iki:ledger:defer", &[("item", &n(i))]);
            }
            1 => {
                sink(
                    &kernel,
                    "urn:iki:ledger:claim",
                    &[("item", &n(i)), ("content", "worker-a")],
                );
            }
            2 => {
                sink(&kernel, "urn:iki:ledger:close", &[("item", &n(i))]);
            }
            _ => {}
        }
    }
    if cycle {
        // two Task-kind-free items nobody asks about, in a cycle
        let x = append(&kernel, "Cycle x", &[("kind", "urn:example:ledger:Cyclic")]);
        let y = append(&kernel, "Cycle y", &[("kind", "urn:example:ledger:Cyclic")]);
        sink(
            &kernel,
            "urn:iki:ledger:link",
            &[("item", &x), ("content", &y), ("type", "blocks")],
        );
        sink(
            &kernel,
            "urn:iki:ledger:link",
            &[("item", &y), ("content", &x), ("type", "blocks")],
        );
    }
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
    all.push(vec![("kind", "urn:example:ledger:Nothing")]);
    all
}

fn answers(kernel: &Kernel) -> Vec<(String, String)> {
    let cap = worker();
    let mut out = Vec::new();
    for filter in filters() {
        for limit in ["0", "1", "3"] {
            for face in ["text/plain", "application/json"] {
                for excluded in ["all", "count", "none"] {
                    let mut args = filter.clone();
                    args.push(("limit", limit));
                    args.push(("as", face));
                    args.push(("excluded", excluded));
                    let key = format!("{filter:?} limit={limit} {face} excluded={excluded}");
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

#[test]
fn every_face_answers_as_it_did_before_the_filter_was_pushed_down() {
    let kernel = corpus(false);
    let got = answers(&kernel);
    if std::env::var("ORACLE_WRITE").is_ok() {
        let text: String = got.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect();
        std::fs::write(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/next_narrowed_oracle.txt"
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
    for ((key, value), line) in got.iter().zip(want) {
        assert_eq!(&format!("{key}\t{value}"), line);
    }
}

/// ★ The one intended change: a `blocks` cycle that reaches no admitted item cannot change a
/// narrowed answer, so it no longer refuses; an unnarrowed `next` still does.
#[test]
fn a_cycle_no_admitted_item_reaches_does_not_refuse() {
    let kernel = corpus(true);
    let cap = worker();
    let ask = |args: &[(&str, &str)]| {
        try_as(
            &kernel,
            &cap,
            ikigai_core::Verb::Source,
            "urn:iki:ledger:next",
            args,
        )
    };
    let plain = ask(&[("limit", "3")]).unwrap_err().to_string();
    assert!(plain.contains("has a cycle"), "{plain}");
    let narrowed = ask(&[("kind", KINDS[0]), ("limit", "3")]).unwrap();
    // the same answer the corpus without the cycle gives
    let clean = try_as(
        &corpus(false),
        &cap,
        ikigai_core::Verb::Source,
        "urn:iki:ledger:next",
        &[("kind", KINDS[0]), ("limit", "3")],
    )
    .unwrap();
    assert_eq!(narrowed, clean);
    let cyclic = ask(&[("kind", "urn:example:ledger:Cyclic")]).unwrap_err();
    assert!(cyclic.to_string().contains("has a cycle"), "{cyclic}");
}
