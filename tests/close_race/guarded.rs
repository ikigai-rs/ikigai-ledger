use super::*;
use ikigai_core::Error;
use sha2::{Digest, Sha256};

const ITEM: &str = "urn:iki:ledger:item:1";
const CLOSE: &str = "urn:iki:ledger:close";
const REOPEN: &str = "urn:iki:ledger:reopen";
fn read(k: &Kernel) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(&source(k, ITEM, &[("as", "application/json")]))
        .unwrap()["item"]
        .clone()
}
// Independent of the new face so the races also exercise an older host.
fn initial() -> String {
    let open = format!("{NS}open");
    format!(
        "sha256:{:x}",
        Sha256::digest(format!(
            "ledger-digest/15:probe0:0:0:{}:{open}0:",
            open.len()
        ))
    )
}

fn arm(s: &Schedule, verb: Verb, iri: &str, args: &[(&str, &str)]) {
    *s.armed.lock().unwrap() = Some(request(verb, iri, args));
}

fn events(k: &Kernel, item: &str, kind: &str) -> Vec<String> {
    let query = format!(
        "SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ ?v <{NS}onItem> <{item}> ; <{NS}editKind> \"{kind}\" }} }}"
    );
    values(k, &query)
}

fn race(verb: Verb, target: &str, args: &[(&str, &str)], winner: &str, win_args: &[(&str, &str)]) {
    let (cell, s) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    let d = initial();
    if winner == CLOSE {
        sink(
            k,
            "urn:iki:ledger:claim",
            &[("item", "#1"), ("content", "holder")],
        );
    }
    let before = read(k);
    s.inspect
        .lock()
        .unwrap()
        .push(request(Verb::Source, ITEM, &[("as", "application/json")]));
    let mut win = win_args.to_vec();
    win.push(("if_digest", &d));
    arm(&s, Verb::Sink, winner, &win);
    let mut lose = args.to_vec();
    lose.push(("if_digest", &d));
    let result = try_verb(k, verb, target, &lose);
    assert!(s.armed.lock().unwrap().is_none());
    assert!(matches!(&result, Err(Error::Conflict(_))), "{result:?}");
    let after = read(k);
    let receipt = String::from_utf8(s.receipt.lock().unwrap().take().unwrap()).unwrap();
    assert!(
        receipt.starts_with(if winner == CLOSE {
            "closed #1"
        } else {
            "updated #1"
        }),
        "{receipt}"
    );
    let snapshot: serde_json::Value =
        serde_json::from_slice(&s.observed.lock().unwrap()[0]).unwrap();
    assert_eq!(
        snapshot["item"], after,
        "the loser did not move modified or any other field"
    );
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains(&d) && msg.contains(after["digest"].as_str().unwrap()),
        "{msg}"
    );
    assert_eq!(before["digest"], d);
    assert_ne!(before["modified"], after["modified"]);
    assert!(values(
        k,
        &format!("SELECT ?v WHERE {{ GRAPH ?g {{ ?v <{NS}conditionHeld> ?m }} }}")
    )
    .is_empty());
    if verb == Verb::Delete {
        // The loser's archive stays (ledger #5526): taking it back could take another delete's
        // with it. It holds the version the loser read, which no reader shows while the item
        // is live.
        assert_eq!(
            values(
                k,
                &format!(
                    "SELECT ?v WHERE {{ GRAPH <{LIVE}:deleted> {{ <{item}> <http://purl.org/dc/terms/title> ?v }} }}"
                )
            ),
            ["probe"]
        );
    }
    if winner == CLOSE {
        assert_eq!(close_events(k, &item).len(), 1);
        assert_eq!(releases(k, &item).len(), 1);
        assert!(events(k, &item, "close").is_empty());
        assert_eq!(comments(k, &item).len(), 1);
        assert_eq!(after["closed_reason"], "done");
    } else {
        assert_eq!(after["title"], "winner");
        assert_eq!(events(k, &item, "edit").len(), 1);
        assert_eq!(values(k,&format!("SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ ?e <{NS}onItem> <{item}> ; <{NS}editField> ?v }} }}")),["title"]);
        assert_eq!(
            values(
                k,
                &format!(
                    "SELECT ?v WHERE {{ GRAPH <{LIVE}> {{ <{item}> <{NS}itemRevision> ?v }} }}"
                )
            ),
            ["1"]
        );
    }
}

#[test]
fn edits() {
    race(
        Verb::Sink,
        ITEM,
        &[("content", "loser")],
        ITEM,
        &[("content", "winner")],
    );
}

#[test]
fn closes_same() {
    race(
        Verb::Sink,
        CLOSE,
        &[("item", "#1"), ("content", "loser")],
        CLOSE,
        &[("item", "#1")],
    );
}

#[test]
fn closes_different() {
    race(
        Verb::Sink,
        CLOSE,
        &[("item", "#1"), ("reason", "wontfix")],
        CLOSE,
        &[("item", "#1")],
    );
}

#[test]
fn delete_after_edit() {
    race(Verb::Delete, ITEM, &[], ITEM, &[("content", "winner")]);
}

#[test]
fn edit_after_close() {
    race(
        Verb::Sink,
        ITEM,
        &[("content", "loser")],
        CLOSE,
        &[("item", "#1")],
    );
}

#[test]
fn comment_does_not_block_edit() {
    let (cell, s) = scheduled();
    let k = cell.get().unwrap();
    append_iri(k, "probe", &[]);
    let before = read(k);
    let tag = || Sha256::digest(source(k, ITEM, &[]));
    let old_tag = tag();
    arm(
        &s,
        Verb::Sink,
        "urn:iki:ledger:comment",
        &[("item", "#1"), ("content", "hello")],
    );
    s.inspect.lock().unwrap().extend([
        request(Verb::Source, ITEM, &[]),
        request(Verb::Source, ITEM, &[("as", "application/json")]),
    ]);
    let answer = sink(
        k,
        ITEM,
        &[("content", "Changed"), ("if_digest", &initial())],
    );
    assert!(answer.starts_with("updated"));
    let observed = s.observed.lock().unwrap();
    let mid: serde_json::Value = serde_json::from_slice(&observed[1]).unwrap();
    assert_ne!(Sha256::digest(&observed[0]), old_tag);
    assert_ne!(mid["item"]["modified"], before["modified"]);
    assert_eq!(mid["item"]["digest"], initial());
    assert_eq!(read(k)["title"], "Changed");
}

#[test]
fn unguarded_last_wins() {
    let (cell, s) = scheduled();
    let k = cell.get().unwrap();
    append_iri(k, "probe", &[]);
    arm(&s, Verb::Sink, ITEM, &[("content", "first")]);
    sink(k, ITEM, &[("content", "last")]);
    assert_eq!(read(k)["title"], "last");
}

fn verdict_race(target: &str) {
    let (cell, s) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    sink(k, CLOSE, &[("item", "#1")]);
    let closed = format!("{NS}closed");
    let done = format!("{NS}done");
    let d = format!(
        "sha256:{:x}",
        Sha256::digest(format!(
            "ledger-digest/15:probe0:0:0:{}:{closed}{}:{done}",
            closed.len(),
            done.len()
        ))
    );
    arm(
        &s,
        Verb::Sink,
        CLOSE,
        &[("item", "#1"), ("reason", "wontfix"), ("if_digest", &d)],
    );
    let result = try_verb(
        k,
        Verb::Sink,
        target,
        &[("item", "#1"), ("if_digest", &d), ("content", "loser")],
    );
    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
    assert_eq!(read(k)["closed_reason"], "wontfix");
    assert_eq!(events(k, &item, "close").len(), 1);
    assert!(comments(k, &item).is_empty());
}

#[test]
fn reclose_after_verdict_change() {
    verdict_race(CLOSE);
}

#[test]
fn reopen_after_verdict_change() {
    verdict_race(REOPEN);
}

#[test]
fn edit_after_takeover() {
    let (cell, schedule) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    let claim = "urn:iki:ledger:claim";
    sink(
        k,
        claim,
        &[("item", "1"), ("content", "first"), ("lease", "1s")],
    );
    arm(
        &schedule,
        Verb::Sink,
        claim,
        &[
            ("item", "1"),
            ("content", "second"),
            ("takeover", "true"),
            ("from", "first"),
            ("lease", "1s"),
        ],
    );
    let result = try_verb(
        k,
        Verb::Sink,
        ITEM,
        &[
            ("content", "lost"),
            ("epoch", "1"),
            ("if_digest", &initial()),
        ],
    );
    assert!(
        matches!(&result,Err(Error::Conflict(msg)) if msg.contains("epoch 2") && !msg.contains("digest")),
        "{result:?}"
    );
    assert!(events(k, &item, "edit").is_empty());
    assert_eq!(read(k)["digest"], initial());
}

#[test]
fn open_reopen_does_not_leave_a_note_after_an_edit() {
    let (cell, schedule) = scheduled();
    let k = cell.get().unwrap();
    let item = append_iri(k, "probe", &[]);
    arm(&schedule, Verb::Sink, ITEM, &[("content", "winner")]);
    let result = try_verb(
        k,
        Verb::Sink,
        REOPEN,
        &[
            ("item", "1"),
            ("content", "loser"),
            ("if_digest", &initial()),
        ],
    );
    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
    assert!(comments(k, &item).is_empty());
}
