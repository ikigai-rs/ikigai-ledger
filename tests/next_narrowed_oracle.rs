//! **A narrowed `next` reads only what it can answer with** (ledger #5111). Its answers are
//! exactly the ones it gave when it read every open item first.
//!
//! `tests/fixtures/next_narrowed_oracle.txt` holds, for a seeded random corpus (kinds, labels,
//! `blocks` within and across kinds, deferrals, claims, leases, closed history) and for every
//! filter, `limit=`, face and exclusion mode, the length and FNV-1a hash of the answer 0.27.8
//! gave, which read every open item. The test asks the same questions under the narrow grants a
//! worker holds and demands the same bytes. Regenerate with `ORACLE_WRITE=1` ONLY on a build
//! that reads every open item. The `parent` cases used to repeat the unfiltered answer.
//! Ledger #5179 replaces only those rows with answers from the forced whole-ledger read.
//!
//! One behavior changed on purpose: a `blocks` cycle that reaches no admitted item no longer
//! refuses a narrowed `next` (`a_cycle_no_admitted_item_reaches_does_not_refuse`).

mod common;

use common::*;
use ikigai_core::{Capability, Clock, Fallback, Kernel, Space, Time};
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

/// ★ The hooks this binary sets (`test_hooks::set_cutoff_for_tests`,
/// `model::set_values_budget_for_tests`) are process-wide, and tests run in parallel in one
/// binary. A test that sets one holds this for writing; every other test holds it for reading,
/// so no answer here is read under a hook another test set.
static HOOKS: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn reading() -> std::sync::RwLockReadGuard<'static, ()> {
    HOOKS.read().unwrap_or_else(|e| e.into_inner())
}

fn setting() -> std::sync::RwLockWriteGuard<'static, ()> {
    HOOKS.write().unwrap_or_else(|e| e.into_inner())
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

fn corpus(cycle: bool) -> Kernel {
    let (kernel, now) = frozen_kernel();
    let mut rng = Lcg(5111);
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
            2 => {
                sink(&kernel, "urn:iki:ledger:close", &[("item", &n(i))]);
            }
            _ => {}
        }
    }
    now.store(T0 + 3_600_000, Ordering::SeqCst);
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
    let _hooks = reading();
    let kernel = corpus(false);
    let got = answers(&kernel);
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

/// ★ The whole-ledger read a large filter gets (ledger #5111) answers the same bytes: run the
/// oracle with a cutoff of zero, so every filtered call takes it. It holds [`HOOKS`] for
/// writing, so the main oracle never runs under the cutoff it sets.
#[test]
fn the_whole_ledger_read_gives_the_same_answers() {
    let _hooks = setting();
    let kernel = corpus(false);
    ikigai_ledger::select::test_hooks::set_cutoff_for_tests(Some(0));
    let got = answers(&kernel);
    ikigai_ledger::select::test_hooks::set_cutoff_for_tests(None);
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
    assert_eq!(want.len(), got.len());
    for ((key, value), line) in got.iter().zip(want) {
        assert_eq!(&format!("{key}\t{value}"), line);
    }
}

/// ★ The one intended change: a `blocks` cycle that reaches no admitted item cannot change a
/// narrowed answer, so it no longer refuses; an unnarrowed `next` still does.
#[test]
fn a_cycle_no_admitted_item_reaches_does_not_refuse() {
    let _hooks = reading();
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

fn ask(kernel: &Kernel, args: &[(&str, &str)]) -> Result<String, ikigai_core::Error> {
    try_as(
        kernel,
        &worker(),
        ikigai_core::Verb::Source,
        "urn:iki:ledger:next",
        args,
    )
}

fn link(kernel: &Kernel, from: &str, to: &str, kind: &str) {
    sink(
        kernel,
        "urn:iki:ledger:link",
        &[("item", from), ("content", to), ("type", kind)],
    );
}

/// ★ Ancestors and descendants of an admitted item are what its answer depends on; a cycle
/// merely connected to them (an ancestor's other child, whose own blocker is cyclic) is not.
#[test]
fn a_cycle_connected_but_not_upstream_or_downstream_does_not_refuse() {
    let _hooks = reading();
    let (kernel, _) = frozen_kernel();
    let a = "urn:example:ledger:A";
    let b = "urn:example:ledger:B";
    append(&kernel, "admitted", &[("kind", a)]); // #1
    append(&kernel, "child of both", &[("kind", b)]); // #2
    append(&kernel, "other parent", &[("kind", b)]); // #3
    append(&kernel, "cycle x", &[("kind", b)]); // #4
    append(&kernel, "cycle y", &[("kind", b)]); // #5
    link(&kernel, "#1", "#2", "blocks");
    link(&kernel, "#3", "#2", "blocks");
    link(&kernel, "#4", "#3", "blocks"); // #3 is connected to #1 through #2 only
    link(&kernel, "#4", "#5", "blocks");
    link(&kernel, "#5", "#4", "blocks");
    let plain = ask(&kernel, &[]).unwrap_err().to_string();
    assert!(plain.contains("has a cycle"), "{plain}");
    // #1's descendants are #2; #3 and the cycle are neither upstream nor downstream of it
    let narrowed = ask(&kernel, &[("kind", a)]).unwrap();
    assert!(narrowed.contains("#1"), "{narrowed}");
    // the other kind has the cycle upstream of its items
    let upstream = ask(&kernel, &[("kind", b)]).unwrap_err().to_string();
    assert!(upstream.contains("has a cycle"), "{upstream}");
}

/// A cycle downstream of an admitted item refuses, as it did: leverage counts what it unblocks.
#[test]
fn a_cycle_downstream_of_an_admitted_item_refuses() {
    let _hooks = reading();
    let (kernel, _) = frozen_kernel();
    append(&kernel, "admitted", &[("kind", "urn:example:ledger:A")]);
    append(&kernel, "x", &[("kind", "urn:example:ledger:B")]);
    append(&kernel, "y", &[("kind", "urn:example:ledger:B")]);
    link(&kernel, "#1", "#2", "blocks");
    link(&kernel, "#2", "#3", "blocks");
    link(&kernel, "#3", "#2", "blocks");
    let error = ask(&kernel, &[("kind", "urn:example:ledger:A")])
        .unwrap_err()
        .to_string();
    assert!(error.contains("has a cycle"), "{error}");
}

/// A cycle made of ready conditions refuses a call that admits an item in it, and no longer
/// one that admits only items outside it.
#[test]
fn a_ready_condition_cycle_refuses_only_where_an_admitted_item_waits() {
    let _hooks = reading();
    let (kernel, _) = frozen_kernel();
    let (a, b, c) = (
        "urn:example:ledger:A",
        "urn:example:ledger:B",
        "urn:example:ledger:C",
    );
    append(&kernel, "waits on two", &[("kind", a)]);
    append(&kernel, "waits on one", &[("kind", b)]);
    append(&kernel, "bystander", &[("kind", c)]);
    link(&kernel, "#1", "#2", "related");
    let condition = READY_ON_CHILDREN.replace("ledger:parent", "ledger:related");
    for item in ["1", "2"] {
        sink(
            &kernel,
            &format!("urn:iki:ledger:item:{item}:condition"),
            &[("when", "ready"), ("content", &condition)],
        );
    }
    let plain = ask(&kernel, &[]).unwrap_err().to_string();
    assert!(plain.contains("cycle through a ready condition"), "{plain}");
    let inside = ask(&kernel, &[("kind", a)]).unwrap_err().to_string();
    assert!(
        inside.contains("cycle through a ready condition"),
        "{inside}"
    );
    let outside = ask(&kernel, &[("kind", c)]).unwrap();
    assert!(outside.contains("bystander"), "{outside}");
}

/// ★ Past one `VALUES` list each list is read on its own; the answer, and the order of what it
/// excludes, must still be the one a single list gives.
#[test]
fn a_read_cut_into_several_lists_answers_as_one_list_does() {
    let _hooks = setting();
    let (kernel, _) = frozen_kernel();
    let a = "urn:example:ledger:A";
    let b = "urn:example:ledger:B";
    for i in 0..40 {
        append(
            &kernel,
            &format!("Item {i}"),
            &[("kind", if i % 2 == 0 { a } else { b })],
        );
    }
    for i in 0..36usize {
        link(
            &kernel,
            &format!("#{}", i + 1),
            &format!("#{}", i + 4),
            "blocks",
        );
    }
    let questions: Vec<Vec<(&str, &str)>> = vec![
        vec![("kind", a), ("limit", "0"), ("as", "application/json")],
        vec![("kind", a), ("limit", "0")],
        vec![("kind", b), ("limit", "5"), ("as", "application/json")],
    ];
    let whole: Vec<String> = questions
        .iter()
        .map(|q| steady(&ask(&kernel, q).unwrap()))
        .collect();
    assert!(whole[0].contains("blocked_by"), "{}", whole[0]);
    ikigai_ledger::model::set_values_budget_for_tests(160);
    let cut: Vec<String> = questions
        .iter()
        .map(|q| steady(&ask(&kernel, q).unwrap()))
        .collect();
    ikigai_ledger::model::set_values_budget_for_tests(0);
    assert_eq!(whole, cut);
}

/// Compare the actual bytes, including generated IRIs and timestamps, on one frozen ledger.
#[test]
fn parent_matches_the_whole_read_on_every_face() {
    use ikigai_ledger::select::test_hooks::{filtered_reads_for_tests, set_cutoff_for_tests};

    let _hooks = setting();
    let (kernel, _) = frozen_kernel();
    append(&kernel, "Goal", &[]);
    append(&kernel, "Later", &[("priority", "3")]);
    append(&kernel, "First", &[("priority", "1")]);
    append(&kernel, "Blocked", &[]);
    append(&kernel, "Outside", &[("priority", "0")]);
    for child in ["#2", "#3", "#4"] {
        link(&kernel, child, "#1", "parent");
    }
    link(&kernel, "#5", "#4", "blocks");

    let answers = |parent: &str| {
        let mut replies = Vec::new();
        for face in ["text/plain", "application/json", "text/turtle"] {
            for excluded in ["all", "count", "none"] {
                replies.push(
                    ask(
                        &kernel,
                        &[("parent", parent), ("as", face), ("excluded", excluded)],
                    )
                    .unwrap(),
                );
            }
        }
        replies
    };
    let (narrow, wide) = filtered_reads_for_tests();
    let actual = answers("1");
    assert_eq!(filtered_reads_for_tests(), (narrow + 9, wide));
    // A different spelling of the same reference avoids the cached answers.
    set_cutoff_for_tests(Some(0));
    let expected = answers("#1");
    set_cutoff_for_tests(None);
    assert_eq!(filtered_reads_for_tests(), (narrow + 9, wide + 9));
    assert_eq!(actual, expected);
    let limited = ask(&kernel, &[("parent", "1"), ("limit", "1")]).unwrap();
    assert!(
        limited.contains("First") && !limited.contains("Later"),
        "{limited}"
    );
    assert!(limited.contains("ready: 2   excluded: 1"), "{limited}");
    assert!(actual[0].find("First").unwrap() < actual[0].find("Later").unwrap());
    assert!(
        actual[0].contains("ready: 2   excluded: 1"),
        "{}",
        actual[0]
    );
}
