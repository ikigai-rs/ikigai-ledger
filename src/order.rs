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
//! every item. With the switch on, a write through this crate's store client that names one or
//! two items ([`MAINTAINED_ITEMS`]) maintains their members in the same update (`maintenance`);
//! one that names no item (migrations) or more than two (the closedAt migration) clears the
//! marker. The offers sweep settles one item per update and maintains each. With the switch off
//! every such write clears it. Request-token records, the offers sweep's removal of lapsed places
//! and a purge's tombstone stamps write no item's type, number, status or times, and do neither
//! (`sparql::update_outside_order_in`). A raw `urn:iki:store:update`
//! bypasses the crate and cannot be covered: the
//! doctor-side check belongs to the backfill item.

use std::sync::atomic::{AtomicBool, Ordering};

use ikigai_core::{Error, Result};

use crate::sparql::StoreClient;

static ON: AtomicBool = AtomicBool::new(false);

/// Turn the switch (process-wide; the last space whose config SETS
/// [`crate::SpaceConfig::ordered_listing`] decides, and a space that never sets it leaves it).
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
/// the item is in. A writer reads these just before its update (the place read) and names the
/// old members they give as constants, guarded on the same values inside the update.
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
#[derive(Clone)]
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
}

/// The SPARQL operations, appended to a writer's own update (so they run in its transaction,
/// AFTER its changes), that move one item's members to the keys its state now gives (ledger
/// #4995, rework 4). `old` is the item's place as read just before the write: its `orderAt`
/// values.
///
/// ★ **Every old entry is a CONSTANT.** The store's scoped door copies, for each pattern of an
/// update, the quads that agree with that pattern's constants (or with the IRIs a `VALUES`
/// block in the pattern's own group lists for its subject); a pattern such as
/// `?leaf <orderMember> ?rest` with nothing listing `?leaf` would copy every member of every
/// set, and past `max_scoped_copy_quads` the store refuses the write. Named by leaf, member
/// string and node, the old entries copy only this item's place and its leaves' and nodes'
/// own quads.
///
/// ★ **The guard.** The place was read before the write, outside its transaction. The first
/// operation checks, inside it, that the item's `orderAt` values are still exactly `old`, and
/// only then removes them and raises a flag on the item's projection subject; every later
/// maintenance operation requires the flag. If another write moved the item in between,
/// nothing is maintained and the marker is cleared instead (the slow, correct path: the next
/// listing takes the SPARQL query until a backfill). The store applies updates one at a time
/// under its single write lock, so this needs a second writer to land between this writer's
/// read and its update; rare, and safe when it happens.
///
/// ★ **Written for the store's algebra bound** (rework 5, third session). The store counts the
/// algebra of a whole update against 1,024 nodes, and only a `DELETE`/`INSERT … WHERE` counts:
/// `DELETE DATA`, `INSERT DATA` and the rows of a `VALUES` table cost nothing. So each step is
/// one operation over a `VALUES` table, never a pattern per set or per edge, and the inverted
/// digits of a descending key are one subtraction, never a lookup per digit.
/// [`MAINTAINED_ITEMS`] items fit one update beside the largest writer's own operations.
///
/// 1. Guard: when the place is unchanged, remove the old members and the old `orderAt`, and
///    raise the flag.
/// 2. Prune the trie edges those members leave empty, in one operation: an edge goes when
///    nothing is left below it but the removed path (no other child on any node of the path
///    below the edge, and no member left in the path's leaf), so the trie equals a backfill.
/// 3. Insert the new members, their trie edges (an edge that exists adds nothing) and
///    `orderAt`, computed in the store from the item's number, status and times exactly as
///    [`key`] computes them: in all four sets or none (see `insert`).
/// 4. Clear the marker when the flag is down (the place changed, or was not this crate's), or
///    when the item is live but got no key, so it is missing from a set it belongs in: the
///    sets are no longer known to be whole.
/// 5. Lower the flag (`DELETE DATA`).
pub(crate) fn maintenance(graph: &str, ledger: &str, id: &str, old: &[String]) -> String {
    maintenance_for(graph, ledger, id, old, false)
}

/// The created sets' places of an item that a write may leave alone (round 8 point 3): `old`
/// holds exactly one place in all-modified and one in all-created, and one in open-modified
/// exactly when it holds one in open-created, all parsed. Answers the kept places (the created
/// ones), the moved ones (the modified ones), whether the item stood in the open sets, and the
/// created key's 17 time digits and number, read back from the all-created member. `None` when
/// the item must be maintained in full: no key yet, or a place that does not fit.
fn split_created(ledger: &str, places: &[Place]) -> Option<Kept> {
    let count = |set: Set| {
        let base = node(ledger, set, "");
        places.iter().filter(|p| p.base == base).count()
    };
    let (am, om, ac, oc) = (
        count(Set::AllModified),
        count(Set::OpenModified),
        count(Set::AllCreated),
        count(Set::OpenCreated),
    );
    if am != 1 || ac != 1 || om > 1 || om != oc || am + om + ac + oc != places.len() {
        return None;
    }
    let created_base = [
        node(ledger, Set::AllCreated, ""),
        node(ledger, Set::OpenCreated, ""),
    ];
    let all_created = places
        .iter()
        .find(|p| p.base == created_base[0])
        .expect("counted above");
    let key = format!("{}{}", all_created.digits, all_created.rest);
    let (time, rest) = (key.get(..17)?, key.get(17..)?);
    let inverted = rest.get(..18)?;
    if !time.bytes().all(|b| b.is_ascii_digit()) || !inverted.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number = 999_999_999_999_999_999u64 - inverted.parse::<u64>().ok()?;
    let moved = places.iter().filter(|p| !created_base.contains(&p.base));
    Some(Kept {
        moved: moved.cloned().collect(),
        open: oc == 1,
        time: time.to_string(),
        number,
    })
}

/// What [`split_created`] answers.
struct Kept {
    moved: Vec<Place>,
    open: bool,
    time: String,
    number: u64,
}

/// [`maintenance`], leaving the two created sets alone when `light` and the item's place allows
/// it (round 8 point 3; see [`split_created`]).
///
/// ★ **Why a write may leave them.** An item's key in a created set is its `created`, its
/// `number` and its IRI, none of which a write changes, and it stands in open-created exactly
/// while its status is open. So a write that does not change the status leaves both created
/// members exactly where they are, and maintaining them only copies their minute leaves through
/// the store's scoped door (the prune lists each old leaf to see whether it empties): a comment
/// on one item of a bulk import copied the import's whole minute. `update_in` asks for the
/// light form unless the writer sent through `StoreClient::update_moving`, which every writer
/// that may change a status does (close, reopen, a state move, delete, import); an item whose
/// place does not fit (no key yet, a set missing) is maintained in full either way.
///
/// ★ **And the safety net, so a writer that changes them anyway can never leave the marker
/// over a wrong set.** The light form's marker step also clears the marker when, after the
/// write, the item is not keyed in all-modified (so it lost its key or is gone), or its status's
/// openness, its `number` or its `created` digits differ from the created places left in place.
/// A writer that changes the status by a variable predicate (a copy) therefore clears the
/// marker instead of moving the item: slow, never wrong.
pub(crate) fn maintenance_for(
    graph: &str,
    ledger: &str,
    id: &str,
    old: &[String],
    light: bool,
) -> String {
    let item = format!("urn:iki:ledger:{ledger}:item:{id}");
    let subject = item_subject(ledger, id);
    let g = |body: &str| format!("GRAPH <{graph}> {{ {body} }}");
    let flag = format!("<{subject}> <{ORDER_GUARD}> true");
    let places: Option<Vec<Place>> = old.iter().map(|at| Place::parse(ledger, at)).collect();
    let kept = places
        .as_deref()
        .filter(|_| light)
        .and_then(|p| split_created(ledger, p));
    let mut ops = Vec::new();
    // An entry this crate did not write (unparsable) never matches: the flag stays down, and
    // step 4 clears the marker.
    if let Some(places) = &places {
        // 1. The guard: exactly the place read, no more and no less.
        let present: String = places
            .iter()
            .map(|p| format!("<{subject}> <{ORDER_AT}> {} . ", literal(&p.at)))
            .collect();
        let listed: Vec<String> = places.iter().map(|p| literal(&p.at)).collect();
        let extra = if listed.is_empty() {
            format!("FILTER NOT EXISTS {{ <{subject}> <{ORDER_AT}> ?other }}")
        } else {
            format!(
                "FILTER NOT EXISTS {{ <{subject}> <{ORDER_AT}> ?other FILTER(?other NOT IN ({})) }}",
                listed.join(", ")
            )
        };
        // In the light form only the modified sets' entries move; the created ones stay.
        let moving: &[Place] = kept
            .as_ref()
            .map_or(places.as_slice(), |k| k.moved.as_slice());
        let removed: String = moving
            .iter()
            .map(|p| {
                format!(
                    "<{}> <{MEMBER}> {} . <{subject}> <{ORDER_AT}> {} . ",
                    p.leaf(),
                    literal(&p.rest),
                    literal(&p.at)
                )
            })
            .collect();
        let delete = if removed.is_empty() {
            String::new()
        } else {
            format!("DELETE {{ {} }} ", g(&removed))
        };
        ops.push(format!(
            "{delete}INSERT {{ {} }} WHERE {{ {} }}",
            g(&flag),
            g(&format!("{present}{extra}"))
        ));
        // 2. The empty edges on the old paths, in one operation.
        if !moving.is_empty() {
            ops.push(prune(&g, &flag, moving));
        }
    }
    let sets: &[Set] = if kept.is_some() {
        &[Set::AllModified, Set::OpenModified]
    } else {
        &[
            Set::AllModified,
            Set::OpenModified,
            Set::AllCreated,
            Set::OpenCreated,
        ]
    };
    ops.push(insert(&g, &flag, ledger, &item, &subject, sets));
    // 4. The marker.
    let marker = marker(ledger);
    let unkept = match &kept {
        None => String::new(),
        // The light form's safety net: keyed in all-modified, and the created places left in
        // place still say the item's openness, number and created digits.
        Some(k) => format!(
            " || NOT EXISTS {{ <{subject}> <{ORDER_AT}> ?am FILTER(STRSTARTS(?am, {am})) }} \
             || NOT EXISTS {{ <{item}> <{NS}status> ?st ; <{NS}number> ?nn ; <{DCT}created> ?cr \
               FILTER((?st = <{NS}open>) = {open} && STR(?nn) = \"{number}\" \
               && SUBSTR(CONCAT(REPLACE(STR(?cr), \"[^0-9]\", \"\"), \"000\"), 1, 17) = \"{time}\") }}",
            am = literal(&node(ledger, Set::AllModified, "")),
            open = k.open,
            number = k.number,
            time = k.time,
        ),
    };
    ops.push(format!(
        "DELETE {{ {} }} WHERE {{ {} }}",
        g(&format!("<{marker}> <{VALID}> ?valid")),
        g(&format!(
            "<{marker}> <{VALID}> ?valid FILTER(NOT EXISTS {{ {flag} }} || \
             (EXISTS {{ <{item}> a <{NS}Item> }} && NOT EXISTS {{ <{subject}> <{ORDER_AT}> ?anyAt }}){unkept})"
        ))
    ));
    // 5. Lower the flag: data, so it costs no algebra.
    ops.push(format!("DELETE DATA {{ {} }}", g(&flag)));
    ops.join(" ;\n")
}

/// Step 2 of [`maintenance`]: one operation that removes every edge of the old paths that
/// leads to nothing but the removed members. Edge `(parent, segment)` to `child` goes when no
/// node from `child` down to the path's leaf has a child other than the path's own next
/// segment, and the leaf holds no member: then everything below it was the removed path. One
/// `WHERE`, evaluated before any of its deletions, so no cascade of operations is needed.
///
/// Each `VALUES` table lists node IRIs in the same group as the pattern it narrows, inside
/// the `EXISTS` too, so the scoped door copies each listed node's own edges and members only.
fn prune(g: &impl Fn(&str) -> String, flag: &str, places: &[Place]) -> String {
    let mut edges = String::new();
    let mut below = String::new();
    let mut leaves = String::new();
    for place in places {
        let nodes: Vec<String> = CUTS
            .iter()
            .map(|cut| format!("<{}{}>", place.base, &place.digits[..*cut]))
            .collect();
        let seg = |level: usize| literal(&place.digits[CUTS[level - 1]..CUTS[level]]);
        let leaf = &nodes[CUTS.len() - 1];
        for level in 1..CUTS.len() {
            let child = &nodes[level];
            edges.push_str(&format!("({} {} {child}) ", nodes[level - 1], seg(level)));
            for (k, below_node) in nodes.iter().enumerate().take(CUTS.len() - 1).skip(level) {
                below.push_str(&format!("({child} {below_node} {}) ", seg(k + 1)));
            }
            leaves.push_str(&format!("({child} {leaf}) "));
        }
    }
    let rest = if below.is_empty() {
        String::new()
    } else {
        format!(
            "FILTER NOT EXISTS {{ VALUES (?under ?n ?keep) {{ {below}}} ?n <{CHILD}> ?x \
             FILTER(?under = ?c && ?x != ?keep) }} "
        )
    };
    format!(
        "DELETE {{ {} }} WHERE {{ {} }}",
        g(&format!("?p <{CHILD}> ?s")),
        g(&format!(
            "{flag} . VALUES (?p ?s ?c) {{ {edges}}} ?p <{CHILD}> ?s . {rest}\
             FILTER NOT EXISTS {{ VALUES (?under ?leaf) {{ {leaves}}} ?leaf <{MEMBER}> ?m \
             FILTER(?under = ?c) }}"
        ))
    )
}

/// Step 3 of [`maintenance`]: the new members, from the state the writer left, in one
/// operation over a `VALUES` table of the four sets and one of the five trie levels.
///
/// ★ **All four sets or none** (rework 5 point 6). An item gets keys only when its `created`,
/// `modified` and `number` pass the listing's own canonical rules (`model::canonical_timestamp`
/// and `model::canonical_number`, the same SPARQL text, mirrored by [`time_digits`] and
/// [`number`]) and each of `created`, `modified`, `number` and `status` has exactly one value.
/// Otherwise it gets none, and step 4 clears the marker: so an item is missing from a set it
/// belongs in exactly when it has no key at all, and the listing falls back to its query,
/// which sorts such an item by its `MIN`/`MAX` and shows it once. (Keyed per value, an item
/// with two `created` would have stood twice in a created set.)
///
/// A canonical time's 17 key digits are its digits with the fraction padded to three: every
/// digit of `YYYY-MM-DDThh:mm:ss.fff`, then `000`, cut at 17.
///
/// The inverted digits of a descending key (`9 - d` per digit) are `99…9 - n` as one integer,
/// zero-padded back to its width: 17 digits of time and 18 of number both fit `xsd:integer`
/// (64 bits), so one subtraction replaces a lookup per digit.
fn insert(
    g: &impl Fn(&str) -> String,
    flag: &str,
    ledger: &str,
    item: &str,
    subject: &str,
    sets: &[Set],
) -> String {
    let rows: String = sets
        .iter()
        .map(|set| {
            format!(
                "(\"{}\" {} {}) ",
                set.name(),
                set.descending(),
                matches!(set, Set::AllModified | Set::AllCreated)
            )
        })
        .collect();
    let xsd_integer = "<http://www.w3.org/2001/XMLSchema#integer>";
    let pad = |var: &str, width: usize| {
        format!(
            "SUBSTR(CONCAT(\"{}\", {var}), STRLEN({var}) + 1)",
            "0".repeat(width)
        )
    };
    let levels: String = (1..CUTS.len())
        .map(|level| format!("({} {}) ", CUTS[level - 1], CUTS[level] - CUTS[level - 1]))
        .collect();
    format!(
        "INSERT {{ {} }} WHERE {{ {} }}",
        g(&format!(
            "?n <{CHILD}> ?seg . ?leaf <{MEMBER}> ?rest . <{subject}> <{ORDER_AT}> ?at ."
        )),
        g(&format!(
            "{flag} . \
             <{item}> a <{NS}Item> ; <{NS}number> ?number ; <{NS}status> ?status ; \
             <{DCT}created> ?created ; <{DCT}modified> ?modified . \
             VALUES (?set ?descending ?all) {{ {rows}}} \
             FILTER(?all || ?status = <{NS}open>) \
             FILTER({created_ok} && {modified_ok} && {number_ok}) \
             FILTER NOT EXISTS {{ VALUES ?p {{ <{DCT}created> <{DCT}modified> <{NS}number> <{NS}status> }} \
               <{item}> ?p ?other \
               FILTER(!sameTerm(?other, IF(?p = <{DCT}created>, ?created, \
                 IF(?p = <{DCT}modified>, ?modified, IF(?p = <{NS}number>, ?number, ?status))))) }} \
             BIND(STR(IF(?descending, ?modified, ?created)) AS ?t) \
             BIND(SUBSTR(CONCAT(REPLACE(?t, \"[^0-9]\", \"\"), \"000\"), 1, 17) AS ?d) \
             BIND(STR(?number) AS ?ns) \
             BIND(STR({max_time} - {xsd_integer}(?d)) AS ?di) \
             BIND(STR({max_number} - {xsd_integer}(?ns)) AS ?ni) \
             BIND(CONCAT(IF(?descending, {}, ?d), {}, \"|\", STR(<{item}>)) AS ?key) \
             BIND(CONCAT(\"urn:iki:ledger:{ledger}:order:set:\", ?set, \":node:\") AS ?base) \
             BIND(IRI(CONCAT(?base, SUBSTR(?key, 1, {LEAF}))) AS ?leaf) \
             BIND(SUBSTR(?key, {}) AS ?rest) \
             BIND(CONCAT(STR(?leaf), \" \", ?rest) AS ?at) \
             VALUES (?from ?width) {{ {levels}}} \
             BIND(IRI(CONCAT(?base, SUBSTR(?key, 1, ?from))) AS ?n) \
             BIND(SUBSTR(?key, ?from + 1, ?width) AS ?seg)",
            pad("?di", 17),
            pad("?ni", 18),
            LEAF + 1,
            max_time = "9".repeat(17),
            max_number = "9".repeat(18),
            created_ok = crate::model::canonical_timestamp("?created"),
            modified_ok = crate::model::canonical_timestamp("?modified"),
            number_ok = crate::model::canonical_number("?number"),
        ))
    )
}

/// How many items one update may maintain; a write naming more clears the marker instead, and
/// lands (rework 5, third session).
///
/// ★ **Why 2.** The store refuses an update past 1,024 algebra nodes
/// (`ikigai_store::budget::MAX_ALGEBRA_NODES`). Measured with the store's own counter, one
/// item's maintenance is at most 154 nodes (an open, keyed item, with the canonical checks of
/// rework 5 point 6). The close measured beside it is a PLAIN close of an open keyed item with
/// no close condition, no `if_digest` and no waiter: 700 nodes with its one item maintained.
/// Two items keep that writer at 854, leaving more than 100 spare; three would take it to
/// 1,008. A `blocks` link names two items (399 nodes). The offers sweep settles one item per
/// update (`wait::settle`) and maintains each; the closedAt migration (up to 400 items) names
/// more, and clears the marker. Pinned by
/// `tests/ordered_listing.rs`, `the_writers_whole_updates_fit_the_stores_algebra_bound`.
///
/// ⚠ **The cap counts items, not size.** A writer's own operations can be much larger: a `done`
/// close of a claimed item with a close condition, sent with `if_digest` and a waiter in its
/// queue, is 1,041 nodes WITH its maintenance since main's guarded close (ledger #5487), past the bound (`a_conditioned_close_with_if_digest_and_a_waiter_lands`),
/// and an `about` Sink takes any number of targets, one operation each. Past the store's
/// algebra or text bound the maintained update is refused before anything is written, and
/// `sparql::update_in` sends the writer's own update again with the marker's clear in place
/// of the maintenance: the write lands and the listing falls back
/// (`an_about_sink_too_large_to_maintain_lands_and_clears_the_marker`).
pub const MAINTAINED_ITEMS: usize = 2;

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

/// 17 digits of a canonical `xsd:dateTime`, `None` otherwise: the listing's own rule
/// (`model::canonical_timestamp`, rework 5 point 6), so a time the listing sorts as doubtful
/// never gets a key. Canonical is `YYYY-MM-DDThh:mm:ss(.f{1,3})?Z`, a year from 1970, an hour
/// to 23, minutes and seconds to 59, and a date the `xsd:dateTime` cast accepts.
pub fn time_digits(t: &str) -> Option<String> {
    let body = t.strip_suffix('Z')?;
    let (main, frac) = body.split_once('.').unwrap_or((body, ""));
    if main.len() != 19
        || (body.contains('.') && frac.is_empty())
        || frac.len() > 3
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let b = main.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let field = |from: usize, to: usize| -> Option<u32> {
        let text = &main[from..to];
        text.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| text.parse().ok())
            .flatten()
    };
    let (year, _, _) = (field(0, 4)?, field(5, 7)?, field(8, 10)?);
    let (hour, minute, second) = (field(11, 13)?, field(14, 16)?, field(17, 19)?);
    if year < 1970 || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    // The date itself: what the store's `xsd:dateTime` cast accepts (no 30 February).
    t.parse::<oxsdatatypes::DateTime>().ok()?;
    let out: String = main.chars().filter(|c| c.is_ascii_digit()).collect();
    Some(format!("{out}{frac:0<3}"))
}

/// The item number of a canonical `xsd:integer` lexical form, `None` otherwise: the listing's
/// rule (`model::canonical_number`), `0` or up to 18 digits with no leading zero. The caller
/// checks the datatype.
pub fn number(lexical: &str) -> Option<u64> {
    let canonical = lexical == "0"
        || (!lexical.is_empty()
            && lexical.len() <= 18
            && !lexical.starts_with('0')
            && lexical.bytes().all(|b| b.is_ascii_digit()));
    canonical.then(|| lexical.parse().ok()).flatten()
}

fn invert(digits: &str) -> String {
    digits
        .bytes()
        .map(|c| char::from(b'9' - (c - b'0')))
        .collect()
}

/// The fixed-width key of an item in `set`: time (inverted when descending), the inverted
/// 18-digit item number (the listing's `DESC(?n)` tie), then `|` and the IRI. `None` when the
/// time is not [`time_digits`]'s 17 digits or the number has more than 18 (the canonical rules
/// give neither).
pub fn key(set: Set, time_digits: &str, number: u64, iri: &str) -> Option<String> {
    if time_digits.len() != 17
        || !time_digits.bytes().all(|b| b.is_ascii_digit())
        || number > 999_999_999_999_999_999
    {
        return None;
    }
    let t = if set.descending() {
        invert(time_digits)
    } else {
        time_digits.to_string()
    };
    Some(format!("{t}{}|{iri}", invert(&format!("{number:018}"))))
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

    thread_local! {
        static RECORDED: std::cell::RefCell<Option<Vec<String>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Record, on this thread, the whole text of every update a writer sends through
    /// `urn:iki:store:graph-update` from now on (its own operations and the maintenance or
    /// invalidation appended to them), until [`recorded`] takes them: so a test measures the
    /// update the store really parses.
    pub fn record_updates() {
        RECORDED.with(|r| *r.borrow_mut() = Some(Vec::new()));
    }

    /// The updates recorded since [`record_updates`], and stop recording.
    pub fn recorded() -> Vec<String> {
        RECORDED.with(|r| r.borrow_mut().take().unwrap_or_default())
    }

    pub(crate) fn record(update: &str) {
        RECORDED.with(|r| {
            if let Some(list) = r.borrow_mut().as_mut() {
                list.push(update.to_string());
            }
        });
    }

    /// One item's maintenance as a writer appends it (`crate::order::maintenance`), so a
    /// test can measure it against the store's algebra bound.
    pub fn maintenance(graph: &str, ledger: &str, id: &str, old: &[String]) -> String {
        super::maintenance(graph, ledger, id, old)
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
        // The bulk writers, each item's maintenance in one update: 128 open items is
        // hypothetical (the offers sweep once named up to 128; it now settles one item per
        // update), and the closedAt migration names up to 400 (closed).
        let many = |n: usize, sets: &[Set]| -> String {
            (0..n)
                .map(|i| maintenance(g, "default", &i.to_string(), &places(&i.to_string(), sets)))
                .collect::<Vec<_>>()
                .join(" ;\n")
        };
        for (name, n, sets) in [
            ("wait sweep, 128 open items", 128, &all[..]),
            (
                "closedAt migration, 400 closed items",
                400,
                &[Set::AllModified, Set::AllCreated][..],
            ),
        ] {
            let (nodes, operations, bytes) = cost(&many(n, sets));
            eprintln!("maintenance, {name}: {nodes} algebra nodes, {operations} operations, {bytes} bytes");
        }
        // The figures the design note and the PR state (rework 5, third session; at 95bbb1c
        // they were 476, 364 and 245 nodes in 27, 17 and 5 operations). Pinned so a change
        // that grows the maintenance is seen here, beside `MAINTAINED_ITEMS`, which they decide.
        assert_eq!(cost(&open), (154, 5, cost(&open).2));
        assert_eq!(cost(&closed), (152, 5, cost(&closed).2));
        assert_eq!(cost(&new), (122, 4, cost(&new).2));
        // No item's maintenance costs more than an open one's: the cap's arithmetic rests on it.
        assert!(cost(&closed).0 <= cost(&open).0 && cost(&new).0 <= cost(&open).0);
    }

    /// Rework 5, point 3b: a ledger named `node` holds `:node:` twice in its node IRIs; the
    /// place still parses, its edges are its own, and a foreign or malformed leaf does not.
    #[test]
    fn a_ledger_named_node_parses_its_places() {
        let leaf = node("node", Set::OpenModified, "202609150000");
        let place = Place::parse("node", &format!("{leaf} 123|x")).expect("parses");
        assert_eq!(place.leaf(), leaf);
        // The prune names the path's own nodes and segments, under this ledger's prefix.
        let ops = maintenance(
            "urn:iki:ledger:graph:node",
            "node",
            "a",
            &[format!("{leaf} 123|x")],
        );
        assert!(ops.contains(&format!(
            "(<{}> \"00\" <{leaf}>)",
            node("node", Set::OpenModified, "2026091500")
        )));
        assert!(ops.contains(&format!(
            "(<{}> \"2026\" <{}>)",
            node("node", Set::OpenModified, ""),
            node("node", Set::OpenModified, "2026")
        )));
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
        let k = |set, t: &str, n| key(set, t, n, "urn:a").unwrap();
        assert!(k(Set::AllModified, &t2, 1) < k(Set::AllModified, &t1, 9));
        assert!(k(Set::AllModified, &t1, 9) < k(Set::AllModified, &t1, 2));
        // Created: earlier first.
        assert!(k(Set::AllCreated, &t1, 1) < k(Set::AllCreated, &t2, 1));
        assert_eq!(
            key(Set::AllCreated, &t1, 1_000_000_000_000_000_000, "urn:a"),
            None
        );
    }

    #[test]
    fn malformed_times_have_no_key() {
        for bad in [
            "yesterday",
            "2026-12-16",
            "2026-12-16T18:47:31+01:00",
            "2026-12-16T18:47:31.1234Z",
            "2026-12-16T18:47:3xZ",
            // The listing's canonical rule (rework 5 point 6): from 1970, a real time and date.
            "1969-12-31T23:59:59Z",
            "2026-12-16T24:00:00Z",
            "2026-12-16T18:60:00Z",
            "2026-12-16T18:47:60Z",
            "2026-02-30T00:00:00Z",
            "2026-12-16T18:47:31.Z",
            "+026-12-16T18:47:31Z",
        ] {
            assert!(time_digits(bad).is_none(), "{bad}");
        }
        assert_eq!(
            time_digits("1970-01-01T00:00:00.5Z").as_deref(),
            Some("19700101000000500")
        );
        assert_eq!(
            time_digits("2028-02-29T23:59:59.25Z").as_deref(),
            Some("20280229235959250")
        );
    }

    #[test]
    fn numbers_follow_the_listings_canonical_rule() {
        assert_eq!(number("0"), Some(0));
        assert_eq!(number("42"), Some(42));
        assert_eq!(number(&"9".repeat(18)), Some(999_999_999_999_999_999));
        for bad in ["", "00", "042", "+1", "-1", "1.0", " 1", &"1".repeat(19)] {
            assert_eq!(number(bad), None, "{bad}");
        }
    }

    #[test]
    fn cursors_are_opaque_and_shape_checked() {
        let k = key(
            Set::OpenModified,
            "20261216184731250",
            7,
            "urn:iki:ledger:default:item:x",
        )
        .unwrap();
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
