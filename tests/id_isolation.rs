//! **One ledger's ids say nothing of how much another writes** (ledger #5399).
//!
//! An id is the millisecond of minting followed by a counter offset by a random nonce. Until
//! the counter was kept for each ledger, one counter served the whole process, so the gap
//! between two ids of your ledger was the number of ids every ledger on the host minted in
//! between: 1 with no write by the other tenant, 8 after seven of its comments. These tests
//! go through the real `comment` endpoint, under a clock that never moves.

mod common;

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use common::*;
use ikigai_core::{Clock, Fallback, Kernel, Space, Time};
use ikigai_store::DurableStore;

/// Crockford base32, lowercase, as ids are written.
const CROCKFORD: &[u8] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// A clock that never moves: every write lands in the same millisecond.
struct Frozen(AtomicU64);

impl Clock for Frozen {
    fn now(&self) -> Time {
        Time::from_millis(self.0.load(Ordering::SeqCst))
    }
}

const NOW: u64 = 1_789_430_400_000;

fn frozen_kernel() -> Kernel {
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(DurableStore::in_memory().unwrap())) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()) as Arc<dyn Space>,
    ]);
    Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
        .with_clock(Arc::new(Frozen(AtomicU64::new(NOW))))
}

fn decode(chars: &str) -> u64 {
    chars.bytes().fold(0u64, |acc, b| {
        let digit = CROCKFORD
            .iter()
            .position(|&c| c == b)
            .unwrap_or_else(|| panic!("{chars} is not Crockford base32"));
        (acc << 5) | digit as u64
    })
}

/// File an item in `ledger`; its number is 1 in a fresh ledger.
fn file(kernel: &Kernel, ledger: &str) {
    sink(
        kernel,
        &format!("urn:iki:ledger:{ledger}:append"),
        &[("content", "an item")],
    );
}

/// Comment on `ledger#1` and return the comment's id, the part after `:comment:`.
fn comment(kernel: &Kernel, ledger: &str, body: &str) -> String {
    let answer = sink(
        kernel,
        &format!("urn:iki:ledger:{ledger}:comment"),
        &[("item", "1"), ("content", body)],
    );
    let marker = format!("urn:iki:ledger:{ledger}:comment:");
    let start = answer.find(&marker).expect("the answer names the comment") + marker.len();
    answer[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// The counter half of an id: its last 13 characters, as a number.
fn sequence(id: &str) -> u64 {
    assert_eq!(id.len(), 23, "{id}");
    decode(&id[10..])
}

/// ★ Seven writes to one ledger do not change the gap between two ids of another. On 0.28.3
/// the second gap was 8.
#[test]
fn seven_writes_to_another_ledger_do_not_move_the_gap_between_ours() {
    let kernel = frozen_kernel();
    file(&kernel, "ours");
    file(&kernel, "theirs");
    let first = sequence(&comment(&kernel, "ours", "one"));
    let quiet = sequence(&comment(&kernel, "ours", "two"));
    for n in 0..7 {
        comment(&kernel, "theirs", &format!("theirs {n}"));
    }
    let busy = sequence(&comment(&kernel, "ours", "three"));
    assert_eq!(quiet.wrapping_sub(first), 1, "no write in between");
    assert_eq!(
        busy.wrapping_sub(quiet),
        1,
        "seven comments in another ledger showed in the gap between two of ours"
    );
}

/// The time of minting stays readable: the first ten characters are the millisecond.
#[test]
fn an_id_still_says_when_it_was_minted() {
    let kernel = frozen_kernel();
    file(&kernel, "dated");
    let id = comment(&kernel, "dated", "when");
    assert_eq!(decode(&id[..10]), NOW, "{id}");
}

/// Comments written in one millisecond keep their order, with writes to another ledger
/// interleaved between them: the tie-break on the id is still mint order within a ledger.
#[test]
fn comments_in_one_millisecond_keep_their_order_across_interleaved_ledgers() {
    let kernel = frozen_kernel();
    file(&kernel, "left");
    file(&kernel, "right");
    let mut left = Vec::new();
    let mut right = Vec::new();
    for n in 0..15 {
        left.push(comment(&kernel, "left", &format!("left comment {n:02}")));
        right.push(comment(&kernel, "right", &format!("right comment {n:02}")));
    }
    for (ledger, ids) in [("left", &left), ("right", &right)] {
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(&sorted, ids, "{ledger}: ids sort in mint order");
        let plain = source(&kernel, &format!("urn:iki:ledger:{ledger}:item:1"), &[]);
        let at: Vec<usize> = (0..15)
            .map(|n| {
                plain
                    .find(&format!("{ledger} comment {n:02}"))
                    .unwrap_or_else(|| panic!("comment {n} is listed:\n{plain}"))
            })
            .collect();
        assert!(
            at.windows(2).all(|w| w[0] < w[1]),
            "{ledger} lists its comments in the order written:\n{plain}"
        );
    }
}

/// Two ledgers of one process never mint the same id, in one millisecond, so merging them
/// later is as safe as merging two processes: their nonces keep them apart.
#[test]
fn two_ledgers_never_mint_the_same_id() {
    let kernel = frozen_kernel();
    file(&kernel, "merge-a");
    file(&kernel, "merge-b");
    let mut ids = HashSet::new();
    for n in 0..100 {
        for ledger in ["merge-a", "merge-b"] {
            let id = comment(&kernel, ledger, &format!("{ledger} {n}"));
            assert!(ids.insert(id.clone()), "{id} was minted twice");
        }
    }
    assert_eq!(ids.len(), 200);
}
