//! **A filtered `next` chooses its read by how many items the filter admits** (ledger #5111).
//! Up to `select::NARROW_MAX_ADMITTED` it reads the admitted items and what they need; above
//! it, it reads every open item, as 0.27.8 did. The answer is the same bytes either way, and a
//! cycle outside what the admitted items reach never refuses a filtered call, on either read.
//!
//! This file is its own test binary and has one test, so the read counters and the cutoff it
//! sets are not shared with another test.

mod common;

use common::*;
use ikigai_core::Capability;
use ikigai_ledger::select;

const A: &str = "urn:example:ledger:A";
const B: &str = "urn:example:ledger:B";
/// Small, so a fixture can sit on both sides of it.
const CUTOFF: usize = 6;

fn worker() -> Capability {
    Capability::scoped(vec![
        "urn:cap:ledger:read:default".to_string(),
        "urn:cap:ledger:claim:default".to_string(),
        "urn:cap:ledger:comment:default".to_string(),
        graph_read("default"),
        graph_write("default"),
    ])
}

fn ask(kernel: &ikigai_core::Kernel, args: &[(&str, &str)]) -> Result<String, ikigai_core::Error> {
    try_as(
        kernel,
        &worker(),
        ikigai_core::Verb::Source,
        "urn:iki:ledger:next",
        args,
    )
    .map(|text| strip_ids(&text))
}

/// Item IRIs end in a random suffix: the bytes that matter are everything else.
fn strip_ids(text: &str) -> String {
    let marker = ":item:";
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let (head, tail) = rest.split_at(at + marker.len());
        out.push_str(head);
        out.push('~');
        rest = tail.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    }
    out.push_str(rest);
    out
}

fn link(kernel: &ikigai_core::Kernel, from: &str, to: &str) {
    sink(
        kernel,
        "urn:iki:ledger:link",
        &[("item", from), ("content", to), ("type", "blocks")],
    );
}

#[test]
fn the_cutoff_picks_the_read_and_never_the_answer() {
    // The read each side of the cutoff gets.
    assert!(select::reads_narrowed_under(CUTOFF, CUTOFF));
    assert!(!select::reads_narrowed_under(CUTOFF + 1, CUTOFF));
    let shipped = select::narrow_cutoff();
    assert!(select::reads_narrowed_under(shipped, shipped));
    assert!(!select::reads_narrowed_under(shipped + 1, shipped));

    // kind A: exactly CUTOFF items; kind B: CUTOFF + 1 items. Blocks among them, one to B.
    let kernel = kernel();
    for i in 0..CUTOFF {
        append(&kernel, &format!("a{i}"), &[("kind", A)]); // #1..#6
    }
    for i in 0..=CUTOFF {
        append(&kernel, &format!("b{i}"), &[("kind", B)]); // #7..#13
    }
    link(&kernel, "#1", "#2");
    link(&kernel, "#2", "#9");
    link(&kernel, "#8", "#3");
    // a cycle among B items that no kind=A item reaches
    link(&kernel, "#12", "#13");
    link(&kernel, "#13", "#12");

    select::set_cutoff_for_tests(Some(CUTOFF));
    let questions: Vec<Vec<(&str, &str)>> = vec![
        vec![("kind", A)],
        vec![("kind", A), ("limit", "0")],
        vec![("kind", A), ("limit", "2")],
        vec![("kind", A), ("as", "application/json")],
        vec![("kind", A), ("limit", "0"), ("as", "application/json")],
    ];
    // kind=B reaches the cycle, so it refuses; its answer is the refusal, on either read.
    let above: Vec<Vec<(&str, &str)>> = vec![
        vec![("kind", B)],
        vec![("kind", B), ("as", "application/json")],
    ];
    let mut at = Vec::new();
    for q in &questions {
        let before = select::filtered_reads_for_tests();
        at.push(ask(&kernel, q));
        let after = select::filtered_reads_for_tests();
        assert_eq!(
            (after.0 - before.0, after.1 - before.1),
            (1, 0),
            "{q:?} admits {CUTOFF}: narrowed"
        );
    }
    let mut over = Vec::new();
    for q in &above {
        let before = select::filtered_reads_for_tests();
        over.push(ask(&kernel, q));
        let after = select::filtered_reads_for_tests();
        assert_eq!(
            (after.0 - before.0, after.1 - before.1),
            (0, 1),
            "{q:?} admits {}: whole",
            CUTOFF + 1
        );
    }
    // the other read, forced, gives the same bytes on every question
    select::set_cutoff_for_tests(Some(usize::MAX - 1));
    for (q, want) in questions.iter().zip(&at) {
        assert_eq!(
            &ask(&kernel, q).map_err(|e| e.to_string()),
            &want.as_ref().map_err(|e| e.to_string()).cloned(),
            "{q:?}"
        );
    }
    for (q, want) in above.iter().zip(&over) {
        assert_eq!(
            &ask(&kernel, q).map_err(|e| e.to_string()),
            &want.as_ref().map_err(|e| e.to_string()).cloned(),
            "{q:?}"
        );
    }
    select::set_cutoff_for_tests(Some(0));
    for (q, want) in questions.iter().zip(&at) {
        assert_eq!(
            &ask(&kernel, q).map_err(|e| e.to_string()),
            &want.as_ref().map_err(|e| e.to_string()).cloned(),
            "{q:?}"
        );
    }
    for (q, want) in above.iter().zip(&over) {
        assert_eq!(
            &ask(&kernel, q).map_err(|e| e.to_string()),
            &want.as_ref().map_err(|e| e.to_string()).cloned(),
            "{q:?}"
        );
    }

    // Cycle rule on both reads: kind=A reaches no cycle, so it answers; unfiltered refuses;
    // kind=B reaches it, so it refuses.
    for cutoff in [CUTOFF, 0, usize::MAX - 1] {
        select::set_cutoff_for_tests(Some(cutoff));
        let a = ask(&kernel, &[("kind", A), ("limit", "0")]);
        assert!(a.is_ok(), "cutoff {cutoff}: {a:?}");
        let plain = ask(&kernel, &[]).unwrap_err().to_string();
        assert!(plain.contains("has a cycle"), "cutoff {cutoff}: {plain}");
        let b = ask(&kernel, &[("kind", B)]).unwrap_err().to_string();
        assert!(b.contains("has a cycle"), "cutoff {cutoff}: {b}");
    }
    select::set_cutoff_for_tests(None);
}
