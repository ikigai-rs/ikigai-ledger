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
use ikigai_ledger::select::test_hooks;

const A: &str = "urn:example:ledger:A";
const B: &str = "urn:example:ledger:B";
const C: &str = "urn:example:ledger:C";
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

/// The same bytes (or the same refusal) for every question, under the cutoff in force.
fn same_answers(
    kernel: &ikigai_core::Kernel,
    questions: &[Vec<(&str, &str)>],
    want: &[Result<String, ikigai_core::Error>],
    read: &str,
) {
    for (q, want) in questions.iter().zip(want) {
        assert_eq!(
            &ask(kernel, q).map_err(|e| e.to_string()),
            &want.as_ref().map_err(|e| e.to_string()).cloned(),
            "{read}: {q:?}"
        );
    }
}

#[test]
fn the_cutoff_picks_the_read_and_never_the_answer() {
    // The read each side of the cutoff gets.
    assert!(test_hooks::reads_narrowed_under(CUTOFF, CUTOFF));
    assert!(!test_hooks::reads_narrowed_under(CUTOFF + 1, CUTOFF));
    let shipped = test_hooks::narrow_cutoff();
    assert!(test_hooks::reads_narrowed_under(shipped, shipped));
    assert!(!test_hooks::reads_narrowed_under(shipped + 1, shipped));

    // kind A: exactly CUTOFF items; kind B: CUTOFF + 1 items, blocks among them and across;
    // kind C: two items in a cycle that no kind=A or kind=B item reaches.
    let kernel = kernel();
    for i in 0..CUTOFF {
        append(&kernel, &format!("a{i}"), &[("kind", A)]); // #1..#6
    }
    for i in 0..=CUTOFF {
        append(&kernel, &format!("b{i}"), &[("kind", B)]); // #7..#13
    }
    append(&kernel, "c0", &[("kind", C)]); // #14
    append(&kernel, "c1", &[("kind", C)]); // #15
    link(&kernel, "#1", "#2");
    link(&kernel, "#2", "#9");
    link(&kernel, "#8", "#3");
    link(&kernel, "#12", "#13");
    link(&kernel, "#10", "#13");
    link(&kernel, "#14", "#15");
    link(&kernel, "#15", "#14");

    test_hooks::set_cutoff_for_tests(Some(CUTOFF));
    let mut below: Vec<Vec<(&str, &str)>> = Vec::new();
    let mut above: Vec<Vec<(&str, &str)>> = Vec::new();
    for (kind, into) in [(A, &mut below), (B, &mut above)] {
        into.push(vec![("kind", kind)]);
        into.push(vec![("kind", kind), ("limit", "0")]);
        into.push(vec![("kind", kind), ("limit", "2")]);
        into.push(vec![("kind", kind), ("as", "application/json")]);
        into.push(vec![
            ("kind", kind),
            ("limit", "0"),
            ("as", "application/json"),
        ]);
        into.push(vec![
            ("kind", kind),
            ("limit", "2"),
            ("as", "application/json"),
        ]);
    }
    let mut at = Vec::new();
    for q in &below {
        let before = test_hooks::filtered_reads_for_tests();
        let answer = ask(&kernel, q);
        assert!(answer.is_ok(), "{q:?}: {answer:?}");
        at.push(answer);
        let after = test_hooks::filtered_reads_for_tests();
        assert_eq!(
            (after.0 - before.0, after.1 - before.1),
            (1, 0),
            "{q:?} admits {CUTOFF}: narrowed"
        );
    }
    let mut over = Vec::new();
    for q in &above {
        let before = test_hooks::filtered_reads_for_tests();
        let answer = ask(&kernel, q);
        // a real ranked answer above the cutoff, not a refusal
        assert!(answer.is_ok(), "{q:?}: {answer:?}");
        over.push(answer);
        let after = test_hooks::filtered_reads_for_tests();
        assert_eq!(
            (after.0 - before.0, after.1 - before.1),
            (0, 1),
            "{q:?} admits {}: whole",
            CUTOFF + 1
        );
    }
    // B's answers are not empty: #8 blocks #3 and is ready, #9, #13 are blocked.
    assert!(over[0].as_ref().unwrap().contains("b1"), "{:?}", over[0]);
    assert!(!over[0].as_ref().unwrap().contains("b6"), "{:?}", over[0]);

    // The other read, forced, gives the same bytes on every question: every question read
    // whole, then every question read narrowed.
    test_hooks::set_cutoff_for_tests(Some(usize::MAX - 1));
    same_answers(&kernel, &below, &at, "narrowed");
    same_answers(&kernel, &above, &over, "narrowed");
    test_hooks::set_cutoff_for_tests(Some(0));
    same_answers(&kernel, &below, &at, "whole");
    same_answers(&kernel, &above, &over, "whole");

    // Cycle rule on every read: kind=C reaches the cycle, so it refuses; kind=A and kind=B
    // reach no cycle, so they answer; unfiltered refuses.
    for cutoff in [CUTOFF, 0, usize::MAX - 1] {
        test_hooks::set_cutoff_for_tests(Some(cutoff));
        for kind in [A, B] {
            let answer = ask(&kernel, &[("kind", kind), ("limit", "0")]);
            assert!(answer.is_ok(), "cutoff {cutoff}, {kind}: {answer:?}");
        }
        let plain = ask(&kernel, &[]).unwrap_err().to_string();
        assert!(plain.contains("has a cycle"), "cutoff {cutoff}: {plain}");
        for json in [false, true] {
            let mut q = vec![("kind", C)];
            if json {
                q.push(("as", "application/json"));
            }
            let c = ask(&kernel, &q).unwrap_err().to_string();
            assert!(c.contains("has a cycle"), "cutoff {cutoff}: {c}");
        }
    }
    test_hooks::set_cutoff_for_tests(None);
}
