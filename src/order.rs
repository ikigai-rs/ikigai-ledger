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
//! items by IRI maintains their members in the same update (`maintenance`); one that names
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

/// The id of `iri` when it is one of this ledger's items (`urn:iki:ledger:{ledger}:item:{id}`,
/// not a sub-resource such as `…:item:{id}:about`), `None` otherwise.
///
/// ★ Writers pass the item IRIs they touch (ledger #4995, rework 4 point 3); nothing scans the
/// update's text, so a comment body that quotes an IRI names no item. The id is then written
/// into the place read and the maintenance as part of an IRI, so it must hold none of the
/// characters an IRI reference forbids; an id that does is no item this crate mints.
pub(crate) fn item_id<'a>(ledger: &str, iri: &'a str) -> Option<&'a str> {
    let id = iri
        .strip_prefix("urn:iki:ledger:")?
        .strip_prefix(ledger)?
        .strip_prefix(":item:")?;
    let legal = |c: char| {
        !c.is_whitespace()
            && !c.is_control()
            && !matches!(
                c,
                ':' | '<' | '>' | '"' | '{' | '}' | '|' | '^' | '`' | '\\'
            )
    };
    (!id.is_empty() && id.chars().all(legal)).then_some(id)
}

/// The guard flag's predicate: set on an item's projection subject by the first operation of
/// its maintenance when the place read before the write is still the item's place, read by
/// every later operation, and removed by the last. It never outlives the update.
pub const ORDER_GUARD: &str = "https://ikigai-rs.dev/ns/ledger#orderGuard";

/// The query that reads the current place of `ids` (their `orderAt` values) just before a
/// write: `?id ?at` rows, one per set an item is in.
pub(crate) fn place_query(graph: &str, ledger: &str, ids: &[String]) -> String {
    let subjects: Vec<String> = ids
        .iter()
        .map(|id| format!("<{}>", item_subject(ledger, id)))
        .collect();
    format!(
        "SELECT ?s ?at WHERE {{ GRAPH <{graph}> {{ VALUES ?s {{ {} }} ?s <{ORDER_AT}> ?at }} }}",
        subjects.join(" ")
    )
}

/// A SPARQL string literal for `text` (quotes, backslashes and line breaks escaped).
fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One old entry of an item's place, as read before the write: the leaf node it sits in, its
/// member string, and the `orderAt` literal that names both.
struct Place {
    at: String,
    /// The leaf's set node prefix, `urn:iki:ledger:{ledger}:order:set:{set}:node:`.
    base: String,
    /// The leaf's 12 key digits.
    digits: String,
    rest: String,
}

impl Place {
    /// An `orderAt` value this crate wrote for `ledger`: a leaf of one of its sets (its
    /// `order:set:` prefix, then exactly [`LEAF`] ASCII digits), a space, the member string.
    /// The prefix is matched whole, so a ledger whose name holds `:node:` (a ledger named
    /// `node`, say) parses like any other; anything else is `None`.
    fn parse(ledger: &str, at: &str) -> Option<Place> {
        let (leaf, rest) = at.split_once(' ')?;
        let base = [
            Set::AllModified,
            Set::OpenModified,
            Set::AllCreated,
            Set::OpenCreated,
        ]
        .into_iter()
        .map(|set| node(ledger, set, ""))
        .find(|base| leaf.starts_with(base.as_str()))?;
        let digits = &leaf[base.len()..];
        if digits.len() != LEAF || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(Place {
            at: at.to_string(),
            base,
            digits: digits.to_string(),
            rest: rest.to_string(),
        })
    }

    fn leaf(&self) -> String {
        format!("{}{}", self.base, self.digits)
    }

    /// The trie edges on this entry's path, deepest first: (parent node, segment, child node).
    fn edges(&self) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for level in (1..CUTS.len()).rev() {
            let (from, to) = (CUTS[level - 1], CUTS[level]);
            out.push((
                format!("{}{}", self.base, &self.digits[..from]),
                self.digits[from..to].to_string(),
                format!("{}{}", self.base, &self.digits[..to]),
            ));
        }
        out
    }
}

/// The SPARQL operations, appended to a writer's own update (so they run in its transaction,
/// AFTER its changes), that move one item's members to the keys its state now gives (ledger
/// #4995, rework 4). `old` is the item's place as read just before the write: its `orderAt`
/// values.
///
/// ★ **Every old entry is a CONSTANT.** The store's scoped door copies, for each pattern of an
/// update, the quads that agree with that pattern's constants; a pattern such as
/// `?leaf <orderMember> ?rest` would copy every member of every set, and past
/// `max_scoped_copy_quads` the store refuses the write. Named by leaf, member string and node,
/// the old entries copy only this item's place and its leaves' and nodes' own quads.
///
/// ★ **The guard.** The place was read before the write, outside its transaction. The first
/// operation checks, inside it, that the item's `orderAt` values are still exactly `old`, and
/// raises a flag on the item's projection subject only then; every maintenance operation
/// requires the flag. If another write moved the item in between, nothing is maintained and
/// the marker is cleared instead (the slow, correct path: the next listing takes the SPARQL
/// query until a backfill). The store applies updates one at a time under its single write
/// lock, so this needs a second writer to land between this writer's read and its update;
/// rare, and safe when it happens.
///
/// 0. Raise the flag when the place is unchanged.
/// 1. Remove the old members.
/// 2. Prune the edges those members leave empty, leaf first, so the trie equals a backfill.
/// 3. Remove the old `orderAt`.
/// 4. Insert the new members, their trie edges (an edge that exists adds nothing) and
///    `orderAt`, computed in the store from the item's number, status and times exactly as
///    [`key`] computes them. An item with a malformed time or number gets no key.
/// 5. Clear the marker when the item is live but got no key: the sets no longer hold every item.
/// 6. Clear the marker when the flag is down (the place changed), and lower the flag.
pub(crate) fn maintenance(graph: &str, ledger: &str, id: &str, old: &[String]) -> String {
    let item = format!("urn:iki:ledger:{ledger}:item:{id}");
    let subject = item_subject(ledger, id);
    let g = |body: &str| format!("GRAPH <{graph}> {{ {body} }}");
    let places: Option<Vec<Place>> = old.iter().map(|at| Place::parse(ledger, at)).collect();
    let mut ops = Vec::new();
    let flag = "<SUBJECT> <GUARD> true";
    // 0. The guard: exactly the place read, no more and no less. An entry this crate did not
    // write (unparsable) never matches, so the flag stays down and the marker is cleared.
    if let Some(places) = &places {
        let present: String = places
            .iter()
            .map(|p| format!("<SUBJECT> <ORDER_AT> {} . ", literal(&p.at)))
            .collect();
        let listed: Vec<String> = places.iter().map(|p| literal(&p.at)).collect();
        let extra = if listed.is_empty() {
            "FILTER NOT EXISTS { <SUBJECT> <ORDER_AT> ?other }".to_string()
        } else {
            format!(
                "FILTER NOT EXISTS {{ <SUBJECT> <ORDER_AT> ?other FILTER(?other NOT IN ({})) }}",
                listed.join(", ")
            )
        };
        ops.push(format!(
            "INSERT {{ {} }} WHERE {{ {} }}",
            g(flag),
            g(&format!("{present}{extra}"))
        ));
        if !places.is_empty() {
            // 1. The old members.
            let members: String = places
                .iter()
                .map(|p| format!("<{}> <MEMBER> {} . ", p.leaf(), literal(&p.rest)))
                .collect();
            ops.push(format!(
                "DELETE {{ {} }} WHERE {{ {} }}",
                g(&members),
                g(flag)
            ));
            // 2. Empty edges on the old paths, deepest first.
            for place in places {
                for (parent, seg, child) in place.edges() {
                    ops.push(format!(
                        "DELETE {{ {} }} WHERE {{ {} }}",
                        g(&format!("<{parent}> <CHILD> {}", literal(&seg))),
                        g(&format!(
                            "{flag} . <{parent}> <CHILD> {} . \
                                 FILTER NOT EXISTS {{ <{child}> <CHILD> ?anyChild }} \
                                 FILTER NOT EXISTS {{ <{child}> <MEMBER> ?anyMember }}",
                            literal(&seg)
                        ))
                    ));
                }
            }
            // 3. The old orderAt.
            let ats: String = places
                .iter()
                .map(|p| format!("<SUBJECT> <ORDER_AT> {} . ", literal(&p.at)))
                .collect();
            ops.push(format!("DELETE {{ {} }} WHERE {{ {} }}", g(&ats), g(flag)));
        }
    }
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
            "<SUBJECT> <GUARD> true . \
             <ITEM> a <{NS}Item> ; <{NS}number> ?number ; <{NS}status> ?status ; \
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
    // 6. The place changed between the read and the write (or was not this crate's): the sets
    // are no longer known to be whole. Then lower the flag.
    ops.push(format!(
        "DELETE {{ {} }} WHERE {{ {} }}",
        g(&format!("<{}> <{VALID}> ?valid", marker(ledger))),
        g(&format!(
            "<{}> <{VALID}> ?valid . FILTER NOT EXISTS {{ {flag} }}",
            marker(ledger)
        ))
    ));
    ops.push(format!(
        "DELETE WHERE {{ {} }}",
        g("<SUBJECT> <GUARD> ?flag")
    ));
    ops.join(" ;\n")
        .replace("<SUBJECT>", &format!("<{subject}>"))
        .replace("<ITEM>", &format!("<{item}>"))
        .replace("<MEMBER>", &format!("<{MEMBER}>"))
        .replace("<CHILD>", &format!("<{CHILD}>"))
        .replace("<ORDER_AT>", &format!("<{ORDER_AT}>"))
        .replace("<GUARD>", &format!("<{ORDER_GUARD}>"))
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

/// The digits of a key before its `|`: 17 of time (to the millisecond) and 18 of number.
const KEY_DIGITS: usize = 35;

/// Whether `key` has the shape [`key`] gives in `ledger`: exactly [`KEY_DIGITS`] ASCII digits,
/// `|`, and an item IRI of this ledger whose id holds no character an IRI or the trie's
/// literals cannot carry. Checked before any slicing, so a forged cursor (one ending inside a
/// multi-byte character, say) is refused, never sliced.
fn cursor_key_is_well_formed(key: &str, ledger: &str) -> bool {
    let Some((digits, iri)) = key.split_once('|') else {
        return false;
    };
    let head = format!("urn:iki:ledger:{ledger}:item:");
    let Some(id) = iri.strip_prefix(&head) else {
        return false;
    };
    digits.len() == KEY_DIGITS
        && digits.bytes().all(|b| b.is_ascii_digit())
        && !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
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
        (Some("v1"), Some(l), Some(s), Some(k)) => {
            if l != ledger || s != set {
                Err(bad(&format!(
                    "this cursor pages another listing (ledger {l}, {}); it cannot continue \
                     this one (ledger {ledger}, {})",
                    s.name(),
                    set.name()
                )))
            } else if !cursor_key_is_well_formed(k, ledger) {
                Err(bad("not a cursor this listing issued"))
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

/// ⚠ Test hooks, compiled only under the non-default `test-hooks` feature (this crate's own
/// tests enable it through a self dev-dependency); a default build has none.
#[cfg(feature = "test-hooks")]
pub mod test_hooks {
    use std::sync::Mutex;

    type Hook = (String, Box<dyn FnOnce() + Send>);
    static BETWEEN: Mutex<Option<Hook>> = Mutex::new(None);

    /// Run `hook` once, in the next write whose own update text contains `needle`, after that
    /// write read its items' places and before it sends its update: the window the guard
    /// covers. The needle keeps a hook from firing in another test's write.
    pub fn between_read_and_update(needle: &str, hook: impl FnOnce() + Send + 'static) {
        *BETWEEN.lock().unwrap() = Some((needle.to_string(), Box::new(hook)));
    }

    pub(crate) fn fire(update: &str) {
        let hook = {
            let mut slot = BETWEEN.lock().unwrap();
            match slot.as_ref() {
                Some((needle, _)) if update.contains(needle.as_str()) => slot.take(),
                _ => None,
            }
        };
        if let Some((_, hook)) = hook {
            hook();
        }
    }
}

#[cfg(test)]
mod tests {

    /// The old places of item `id` in `sets`, as the place read returns them.
    fn places(id: &str, sets: &[Set]) -> Vec<String> {
        sets.iter()
            .map(|set| {
                format!(
                    "{} {}|urn:iki:ledger:default:item:{id}",
                    node("default", *set, "202612220931"),
                    "7".repeat(35)
                )
            })
            .collect()
    }

    /// The store's algebra nodes, operations and text bytes for `ops`.
    fn cost(ops: &str) -> (usize, usize, usize) {
        let update = spargebra::SparqlParser::new()
            .parse_update(ops)
            .expect("the maintenance parses");
        let nodes = ikigai_store::budget::measure_update(&update).nodes();
        (nodes, update.operations.len(), ops.len())
    }

    /// Rework 5, point 5: one item's maintenance measured with the store's own counter against
    /// [`ikigai_store::budget::MAX_ALGEBRA_NODES`].
    #[test]
    fn the_maintenance_fits_the_stores_algebra_bound() {
        let g = "urn:iki:ledger:graph:default";
        let all = [
            Set::AllModified,
            Set::OpenModified,
            Set::AllCreated,
            Set::OpenCreated,
        ];
        let open = maintenance(g, "default", "1", &places("1", &all));
        let closed = maintenance(
            g,
            "default",
            "1",
            &places("1", &[Set::AllModified, Set::AllCreated]),
        );
        let new = maintenance(g, "default", "1", &[]);
        for (name, ops) in [("open", &open), ("closed", &closed), ("new", &new)] {
            let (nodes, operations, bytes) = cost(ops);
            eprintln!("maintenance, {name} item: {nodes} algebra nodes, {operations} operations, {bytes} bytes");
        }
        // The figures the design note and the PR state (rework 5 point 5). Two open items
        // take 952 of the 1,024 nodes, which leaves a writer 72: a link's own operations take
        // 91 (`a_link_between_two_open_items_lands_and_maintains_the_sets`), so the cap that
        // fits every writer is ONE item, under 2. The remedy is the hub's choice.
        assert_eq!(cost(&open).0, 476);
        assert_eq!(cost(&closed).0, 364);
        assert_eq!(cost(&new).0, 245);
        let two = format!(
            "{open} ;\n{}",
            maintenance(g, "default", "2", &places("2", &all))
        );
        assert!(cost(&two).0 + 91 > ikigai_store::budget::MAX_ALGEBRA_NODES);
    }

    /// Rework 5, point 3b: a ledger named `node` holds `:node:` twice in its node IRIs; the
    /// place still parses, its edges are its own, and a foreign or malformed leaf does not.
    #[test]
    fn a_ledger_named_node_parses_its_places() {
        let leaf = node("node", Set::OpenModified, "202609150000");
        let place = Place::parse("node", &format!("{leaf} 123|x")).expect("parses");
        assert_eq!(place.leaf(), leaf);
        let edges = place.edges();
        assert_eq!(
            edges[0],
            (
                node("node", Set::OpenModified, "2026091500"),
                "00".to_string(),
                leaf.clone()
            )
        );
        assert_eq!(edges[4].0, node("node", Set::OpenModified, ""));
        assert_eq!(edges[4].1, "2026");
        // Another ledger's leaf, a short or non-digit key, or no member: refused.
        assert!(Place::parse("default", &format!("{leaf} 123|x")).is_none());
        let short = node("node", Set::OpenModified, "20260915000");
        assert!(Place::parse("node", &format!("{short} 1|x")).is_none());
        let letters = node("node", Set::OpenModified, "2026091500ab");
        assert!(Place::parse("node", &format!("{letters} 1|x")).is_none());
        assert!(Place::parse("node", &leaf).is_none());
        // And the maintenance names the old member as a constant, so the ledger is maintained.
        let ops = maintenance(
            "urn:iki:ledger:graph:node",
            "node",
            "a",
            &[format!("{leaf} 123|x")],
        );
        assert!(ops.contains(&format!("<{leaf}> <{MEMBER}> \"123|x\"")));
    }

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
