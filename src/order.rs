//! The ordered projection and its keyset cursor (ledger #4995, `docs/design/ordered-listing.md`).
//!
//! Four declared sets (all and open items, each by `-modified` and by `created`) kept as
//! ordinary quads in the LEDGER'S OWN graph, so one store update can carry a writer's change and
//! the projection's, under the grants the ledger's own reads and writes already take. (A
//! separate projection graph cannot be written by the same update: the store's narrow door
//! confines an update to one graph.)
//!
//! ⚠ **Off by default, and only ever exact.** The fast path answers a page only when the host
//! turned the switch on ([`crate::SpaceConfig::ordered_listing`]) AND the ledger carries the
//! validity marker the key backfill (ledger #4996, not shipped here) writes after it keyed
//! every item. With the switch on, a write through this crate's store client that names its
//! items by IRI maintains their members in the same update ([`maintenance`]); one that names
//! no item (purge, migrations, bulk sweeps) clears the marker. With the switch off every write
//! clears it. A raw `urn:iki:store:update` bypasses the crate and cannot be covered: the
//! doctor-side check belongs to the backfill item.

use std::sync::atomic::{AtomicBool, Ordering};

use ikigai_core::{Error, Result};

use crate::sparql::StoreClient;

static ON: AtomicBool = AtomicBool::new(false);

/// Turn the switch (process-wide; the last [`crate::space_with`] decides).
pub(crate) fn set_enabled(on: bool) {
    ON.store(on, Ordering::SeqCst);
}

/// Whether the switch is on.
pub fn enabled() -> bool {
    ON.load(Ordering::SeqCst)
}

/// The trie's edge predicate (a node's child segment) and member predicate (a minute bucket's
/// `rest|iri` literal), and the marker's predicate.
pub const CHILD: &str = "https://ikigai-rs.dev/ns/ledger#orderChild";
/// See [`CHILD`].
pub const MEMBER: &str = "https://ikigai-rs.dev/ns/ledger#orderMember";
/// See [`CHILD`].
pub const VALID: &str = "https://ikigai-rs.dev/ns/ledger#orderValid";
/// An item's projection subject's predicate: one `"{leaf node IRI} {member}"` literal per set
/// the item is in, so a writer finds the item's old members without reading first.
pub const ORDER_AT: &str = "https://ikigai-rs.dev/ns/ledger#orderAt";

const NS: &str = "https://ikigai-rs.dev/ns/ledger#";
const DCT: &str = "http://purl.org/dc/terms/";
/// Where each trie level ends in a key: the prefix lengths of the nodes on a key's path.
const CUTS: [usize; 6] = [0, 4, 6, 8, 10, 12];

const SEGMENTS: [usize; 4] = [4, 2, 2, 2];
/// Key digits up to and including the minute: the leaf bucket.
pub const LEAF: usize = 12;

/// The four declared sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// Every item, latest modified first.
    AllModified,
    /// Open items, latest modified first.
    OpenModified,
    /// Every item, earliest created first.
    AllCreated,
    /// Open items, earliest created first.
    OpenCreated,
}

impl Set {
    /// The set's name, in node IRIs and cursors.
    pub fn name(self) -> &'static str {
        match self {
            Set::AllModified => "all-modified",
            Set::OpenModified => "open-modified",
            Set::AllCreated => "all-created",
            Set::OpenCreated => "open-created",
        }
    }

    fn parse(name: &str) -> Option<Set> {
        [
            Set::AllModified,
            Set::OpenModified,
            Set::AllCreated,
            Set::OpenCreated,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }

    /// Whether keys in this set hold the time inverted (descending order).
    pub fn descending(self) -> bool {
        matches!(self, Set::AllModified | Set::OpenModified)
    }
}

/// The validity marker's subject for a ledger.
pub fn marker(ledger: &str) -> String {
    format!("urn:iki:ledger:{ledger}:order:marker")
}

/// A trie node's subject.
pub fn node(ledger: &str, set: Set, prefix: &str) -> String {
    format!(
        "urn:iki:ledger:{ledger}:order:set:{}:node:{prefix}",
        set.name()
    )
}

/// The projection subject of an item (`id` is the item IRI's last segment), under the ledger's
/// `order:` names, which no item query sees.
pub fn item_subject(ledger: &str, id: &str) -> String {
    format!("urn:iki:ledger:{ledger}:order:item:{id}")
}

/// The ids of the ledger's items an update names by IRI (`<urn:iki:ledger:{ledger}:item:{id}>`,
/// not a sub-resource such as `…:item:{id}:about`), each once.
pub(crate) fn named_items(update: &str, ledger: &str) -> Vec<String> {
    let head = format!("<urn:iki:ledger:{ledger}:item:");
    let mut out: Vec<String> = Vec::new();
    let mut rest = update;
    while let Some(at) = rest.find(&head) {
        rest = &rest[at + head.len()..];
        let end = rest.find(|c: char| c == '>' || c == ':' || c.is_whitespace() || c == '<');
        if let Some(end) = end {
            if rest[end..].starts_with('>') && end > 0 {
                let id = &rest[..end];
                if !out.iter().any(|known| known == id) {
                    out.push(id.to_string());
                }
            }
        }
    }
    out
}

/// The SPARQL operations, appended to a writer's own update (so they run in its transaction,
/// AFTER its changes), that move one item's members to the keys its state now gives (ledger
/// #4995, decision C). No read before the write: each operation's WHERE finds what it needs in
/// the graph as the writer's operations left it.
///
/// 1. Remove the item's old members (named by its projection subject's `orderAt`).
/// 2. Prune the edges those members leave empty, leaf first, so the trie equals a backfill.
/// 3. Remove the old `orderAt`.
/// 4. Insert the new members, their trie edges (an edge that exists adds nothing) and
///    `orderAt`, computed in the store from the item's number, status and times exactly as
///    [`key`] computes them. An item with a malformed time or number gets no key.
/// 5. Clear the marker when the item is live but got no key: the sets no longer hold every item.
pub(crate) fn maintenance(graph: &str, ledger: &str, id: &str) -> String {
    let item = format!("urn:iki:ledger:{ledger}:item:{id}");
    let subject = item_subject(ledger, id);
    let g = |body: &str| format!("GRAPH <{graph}> {{ {body} }}");
    let mut ops = Vec::new();
    // 1. The old members.
    ops.push(format!(
        "DELETE {{ {} }} WHERE {{ {} }}",
        g("?leaf <MEMBER> ?rest"),
        g("<SUBJECT> <ORDER_AT> ?at . BIND(IRI(STRBEFORE(?at, \" \")) AS ?leaf) BIND(STRAFTER(?at, \" \") AS ?rest)")
    ));
    // 2. Empty edges on the old paths, deepest first.
    for level in (1..CUTS.len()).rev() {
        let (from, to) = (CUTS[level - 1], CUTS[level]);
        ops.push(format!(
            "DELETE {{ {} }} WHERE {{ {} }}",
            g("?parent <CHILD> ?seg"),
            g(&format!(
                "<SUBJECT> <ORDER_AT> ?at . \
                 BIND(STRBEFORE(?at, \" \") AS ?leafIri) \
                 BIND(CONCAT(STRBEFORE(?leafIri, \":node:\"), \":node:\") AS ?base) \
                 BIND(STRAFTER(?leafIri, \":node:\") AS ?p) \
                 BIND(IRI(CONCAT(?base, SUBSTR(?p, 1, {from}))) AS ?parent) \
                 BIND(IRI(CONCAT(?base, SUBSTR(?p, 1, {to}))) AS ?child) \
                 BIND(SUBSTR(?p, {}, {}) AS ?seg) \
                 ?parent <CHILD> ?seg . \
                 FILTER NOT EXISTS {{ ?child <CHILD> ?anyChild }} \
                 FILTER NOT EXISTS {{ ?child <MEMBER> ?anyMember }}",
                from + 1,
                to - from
            ))
        ));
    }
    // 3. The old orderAt.
    ops.push(format!(
        "DELETE WHERE {{ {} }}",
        g("<SUBJECT> <ORDER_AT> ?at")
    ));
    // 4. The new members, from the state the writer left.
    let canon = "^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}([.][0-9]{1,3})?Z$";
    let invert = |var: &str, len: usize| {
        let digits: Vec<String> = (1..=len)
            .map(|i| {
                format!(
                    "SUBSTR(\"9876543210\", <http://www.w3.org/2001/XMLSchema#integer>(SUBSTR({var}, {i}, 1)) + 1, 1)"
                )
            })
            .collect();
        format!("CONCAT({})", digits.join(", "))
    };
    let mut edges = String::new();
    for level in 1..CUTS.len() {
        edges.push_str(&format!("?n{} <CHILD> ?s{level} . ", level - 1));
    }
    let mut binds = String::new();
    for level in 1..CUTS.len() {
        let (from, to) = (CUTS[level - 1], CUTS[level]);
        binds.push_str(&format!(
            "BIND(IRI(CONCAT(?base, SUBSTR(?key, 1, {from}))) AS ?n{}) BIND(SUBSTR(?key, {}, {}) AS ?s{level}) ",
            level - 1,
            from + 1,
            to - from
        ));
    }
    ops.push(format!(
        "INSERT {{ {} }} WHERE {{ {} }}",
        g(&format!(
            "{edges}?leaf <MEMBER> ?rest . <SUBJECT> <ORDER_AT> ?at ."
        )),
        g(&format!(
            "<ITEM> a <{NS}Item> ; <{NS}number> ?number ; <{NS}status> ?status ; \
             <{DCT}created> ?created ; <{DCT}modified> ?modified . \
             VALUES ?set {{ \"all-modified\" \"open-modified\" \"all-created\" \"open-created\" }} \
             FILTER(STRSTARTS(?set, \"all-\") || ?status = <{NS}open>) \
             BIND(STR(IF(STRENDS(?set, \"-modified\"), ?modified, ?created)) AS ?t) \
             FILTER(REGEX(?t, \"{canon}\")) \
             BIND(CONCAT(REPLACE(SUBSTR(?t, 1, 19), \"[^0-9]\", \"\"), \
                         SUBSTR(CONCAT(REPLACE(SUBSTR(?t, 21), \"Z\", \"\"), \"000\"), 1, 3)) AS ?d) \
             BIND(STR(?number) AS ?ns) \
             FILTER(REGEX(?ns, \"^[0-9]{{1,18}}$\")) \
             BIND(SUBSTR(CONCAT(\"000000000000000000\", ?ns), STRLEN(?ns) + 1) AS ?num) \
             BIND(IF(STRENDS(?set, \"-modified\"), {}, ?d) AS ?time) \
             BIND(CONCAT(?time, {}, \"|\", STR(<ITEM>)) AS ?key) \
             BIND(CONCAT(\"urn:iki:ledger:{ledger}:order:set:\", ?set, \":node:\") AS ?base) \
             {binds}\
             BIND(IRI(CONCAT(?base, SUBSTR(?key, 1, {LEAF}))) AS ?leaf) \
             BIND(SUBSTR(?key, {}) AS ?rest) \
             BIND(CONCAT(STR(?leaf), \" \", ?rest) AS ?at)",
            invert("?d", 17),
            invert("?num", 18),
            LEAF + 1
        ))
    ));
    // 5. A live item without a key: the sets are no longer whole.
    ops.push(format!(
        "DELETE {{ {} }} WHERE {{ {} }}",
        g(&format!("<{}> <{VALID}> ?valid", marker(ledger))),
        g(&format!(
            "<{}> <{VALID}> ?valid . <ITEM> a <{NS}Item> . \
             FILTER NOT EXISTS {{ <SUBJECT> <ORDER_AT> ?anyAt }}",
            marker(ledger)
        ))
    ));
    ops.join(" ;\n")
        .replace("<SUBJECT>", &format!("<{subject}>"))
        .replace("<ITEM>", &format!("<{item}>"))
        .replace("<MEMBER>", &format!("<{MEMBER}>"))
        .replace("<CHILD>", &format!("<{CHILD}>"))
        .replace("<ORDER_AT>", &format!("<{ORDER_AT}>"))
}

/// The clause a writer appends to its update so the marker goes in the same transaction.
pub(crate) fn invalidation(graph: &str, ledger: &str) -> String {
    format!(
        "DELETE WHERE {{ GRAPH <{graph}> {{ <{}> <{VALID}> ?o }} }}",
        marker(ledger)
    )
}

/// The ledger a live graph IRI names (`urn:iki:ledger:graph:{name}`), `None` for the graveyard,
/// the session graph and any other graph.
pub(crate) fn live_ledger(graph: &str) -> Option<&str> {
    let name = graph.strip_prefix("urn:iki:ledger:graph:")?;
    (!name.contains(':')).then_some(name)
}

/// 17 digits of a canonical `xsd:dateTime` (`YYYY-MM-DDThh:mm:ss(.fff)?Z`), `None` otherwise.
pub fn time_digits(t: &str) -> Option<String> {
    let t = t.strip_suffix('Z')?;
    let (main, frac) = t.split_once('.').unwrap_or((t, ""));
    if main.len() != 19 || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let b = main.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let out: String = main.chars().filter(|c| c.is_ascii_digit()).collect();
    (out.len() == 14).then(|| format!("{out}{frac:0<3}"))
}

fn invert(digits: &str) -> String {
    digits
        .bytes()
        .map(|c| char::from(b'9' - (c - b'0')))
        .collect()
}

/// The fixed-width key of an item in `set`: time (inverted when descending), the inverted
/// 18-digit item number (the listing's `DESC(?n)` tie), then `|` and the IRI.
pub fn key(set: Set, time_digits: &str, number: u64, iri: &str) -> String {
    let t = if set.descending() {
        invert(time_digits)
    } else {
        time_digits.to_string()
    };
    format!("{t}{}|{iri}", invert(&format!("{number:018}")))
}

/// The quads that put one key in `set`: its trie edges and its bucket membership.
pub fn key_quads(ledger: &str, set: Set, key: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for len in SEGMENTS.iter().chain(std::iter::once(&(LEAF - 10))) {
        out.push_str(&format!(
            "<{}> <{CHILD}> \"{}\" .\n",
            node(ledger, set, &key[..at]),
            &key[at..at + len]
        ));
        at += len;
    }
    out.push_str(&format!(
        "<{}> <{MEMBER}> \"{}\" .\n",
        node(ledger, set, &key[..LEAF]),
        &key[LEAF..]
    ));
    out
}

/// An opaque cursor: the position after the last row returned, and the listing shape it
/// belongs to (ledger and set).
pub fn encode_cursor(ledger: &str, set: Set, key: &str) -> String {
    let raw = format!("v1|{ledger}|{}|{key}", set.name());
    raw.bytes().map(|b| format!("{b:02x}")).collect()
}

/// Read a cursor back, refusing one from another listing shape or one that is not a cursor.
pub fn decode_cursor(text: &str, ledger: &str, set: Set) -> Result<String> {
    let bad = |detail: &str| Error::InvalidArgument {
        name: "cursor".to_string(),
        detail: detail.to_string(),
    };
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("not a cursor this listing issued"));
    }
    let bytes: Vec<u8> = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap_or(0))
        .collect();
    let raw = String::from_utf8(bytes).map_err(|_| bad("not a cursor this listing issued"))?;
    let mut parts = raw.splitn(4, '|');
    let (v, l, s, k) = (parts.next(), parts.next(), parts.next(), parts.next());
    match (v, l, s.and_then(Set::parse), k) {
        (Some("v1"), Some(l), Some(s), Some(k)) if k.len() > LEAF => {
            if l != ledger || s != set {
                Err(bad(&format!(
                    "this cursor pages another listing (ledger {l}, {}); it cannot continue \
                     this one (ledger {ledger}, {})",
                    s.name(),
                    set.name()
                )))
            } else {
                Ok(k.to_string())
            }
        }
        _ => Err(bad("not a cursor this listing issued")),
    }
}

/// Whether the ledger carries the validity marker.
pub(crate) async fn valid(client: &StoreClient<'_, '_>) -> Result<bool> {
    client
        .ask(&format!(
            "ASK {{ {} }}",
            client.in_graph(&format!(
                "<{}> <{VALID}> ?o",
                marker(client.ledger().name())
            ))
        ))
        .await
}

async fn lookup(
    client: &StoreClient<'_, '_>,
    subject: &str,
    predicate: &str,
) -> Result<Vec<String>> {
    let rows = client
        .select(&format!(
            "SELECT ?o WHERE {{ {} }}",
            client.in_graph(&format!("<{subject}> <{predicate}> ?o"))
        ))
        .await?;
    let mut out: Vec<String> = rows
        .iter()
        .filter_map(|r| r.get("o").map(|b| b.value.clone()))
        .collect();
    out.sort();
    Ok(out)
}

/// Up to `limit` keys of `set` after `after` (exclusive), in the set's order.
pub(crate) async fn page(
    client: &StoreClient<'_, '_>,
    set: Set,
    after: Option<&str>,
    limit: usize,
) -> Result<Vec<String>> {
    let ledger = client.ledger().name().to_string();
    let mut out = Vec::new();
    // An explicit stack of (prefix, bound) frames, so the walk is iterative.
    fn frames(prefix: String, bound: Option<String>) -> (String, Option<String>) {
        (prefix, bound)
    }
    let mut stack = vec![frames(String::new(), after.map(str::to_string))];
    while let Some((prefix, bound)) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        if prefix.len() == LEAF {
            for rest in lookup(client, &node(&ledger, set, &prefix), MEMBER).await? {
                let k = format!("{prefix}{rest}");
                if bound.as_deref().is_some_and(|b| k.as_str() <= b) {
                    continue;
                }
                out.push(k);
                if out.len() >= limit {
                    break;
                }
            }
            continue;
        }
        let mut next = Vec::new();
        for seg in lookup(client, &node(&ledger, set, &prefix), CHILD).await? {
            let child = format!("{prefix}{seg}");
            let inner = match bound.as_deref() {
                Some(b) if b.len() >= child.len() && b[..child.len()] > *child.as_str() => continue,
                Some(b) if b.len() >= child.len() && b[..child.len()] == *child.as_str() => {
                    Some(b.to_string())
                }
                _ => None,
            };
            next.push(frames(child, inner));
        }
        // Depth first in key order: push in reverse so the smallest pops first.
        stack.extend(next.into_iter().rev());
    }
    Ok(out)
}

/// The IRI at the end of a key.
pub fn key_iri(key: &str) -> &str {
    key.split_once('|').map_or(key, |(_, iri)| iri)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_sort_in_listing_order() {
        let t1 = time_digits("2026-12-16T18:47:31.250Z").unwrap();
        let t2 = time_digits("2026-12-16T18:47:32Z").unwrap();
        assert_eq!(t2, "20261216184732000");
        // Descending: later time first; same time, higher number first.
        assert!(key(Set::AllModified, &t2, 1, "urn:a") < key(Set::AllModified, &t1, 9, "urn:a"));
        assert!(key(Set::AllModified, &t1, 9, "urn:a") < key(Set::AllModified, &t1, 2, "urn:a"));
        // Created: earlier first.
        assert!(key(Set::AllCreated, &t1, 1, "urn:a") < key(Set::AllCreated, &t2, 1, "urn:a"));
    }

    #[test]
    fn malformed_times_have_no_key() {
        for bad in [
            "yesterday",
            "2026-12-16",
            "2026-12-16T18:47:31+01:00",
            "2026-12-16T18:47:31.1234Z",
            "2026-12-16T18:47:3xZ",
        ] {
            assert!(time_digits(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn cursors_are_opaque_and_shape_checked() {
        let k = key(
            Set::OpenModified,
            "20261216184731250",
            7,
            "urn:iki:ledger:default:item:x",
        );
        let c = encode_cursor("default", Set::OpenModified, &k);
        assert_eq!(decode_cursor(&c, "default", Set::OpenModified).unwrap(), k);
        assert!(decode_cursor(&c, "default", Set::AllModified).is_err());
        assert!(decode_cursor(&c, "acme", Set::OpenModified).is_err());
        assert!(decode_cursor("zz", "default", Set::OpenModified).is_err());
        assert!(decode_cursor("", "default", Set::OpenModified).is_err());
    }

    #[test]
    fn live_graphs_only() {
        assert_eq!(live_ledger("urn:iki:ledger:graph:default"), Some("default"));
        assert_eq!(live_ledger("urn:iki:ledger:graph:default:deleted"), None);
        assert_eq!(live_ledger("urn:iki:ledger:graph:default:session"), None);
        assert_eq!(live_ledger("urn:iki:other"), None);
    }
}
