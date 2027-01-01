//! The resources for close and ready conditions (ledger #4825 and #4826), the transactional
//! close check, and the doctor's condition checks.
//!
//! ```text
//! urn:iki:ledger:{ledger}:item:{id}:condition                Source  read:     what is still missing
//!                                                            Sink    write:    declare (when=close or ready, Turtle)
//!                                                            Delete  write:    remove (when=close or ready)
//! urn:iki:ledger:{ledger}:item:{id}:condition:use:{use}:met  Exists  read:     does it hold?
//! urn:iki:ledger:{ledger}:item:{id}:condition:use:close:stuck Exists  read:     is it stuck?
//! urn:iki:ledger:{ledger}:acknowledgment                     Sink    comment:  a principal party's part
//! urn:iki:ledger:evidence-kind:name:{name}                   Source  any read: a kind this host registers
//!                                                            Exists
//! ```
//!
//! ★ **Every fact the check reads is in the item's ledger graph**: the condition, the links and
//! labels that pick out item parties, their status events and the acknowledgments. Every read
//! here is confined to that graph and cached on its thread alone, so a condition adds no
//! dependency on the clock or on another graph.

use super::*;

use std::collections::BTreeMap;

use crate::condition::{self as cond, EvidenceKind, Parties};

/// What this host checks a condition with, fixed at boot: the kinds it registers and the
/// bound on one check's text. Reads as the kinds' slice.
pub(crate) type Kinds = Arc<Checking>;

/// The kinds a host registers and its bound on one check's SPARQL text (ledger #4825).
#[derive(Debug, Clone)]
pub(crate) struct Checking {
    pub(crate) kinds: Vec<EvidenceKind>,
    pub(crate) query_bytes: usize,
}

impl std::ops::Deref for Checking {
    type Target = [EvidenceKind];

    fn deref(&self) -> &[EvidenceKind] {
        &self.kinds
    }
}

/// The release that first checks a close condition: a host older than it closes over one.
pub(super) const FIRST_CHECKING_RELEASE: &str = "0.27.6";

/// Which condition of an item: close, ready, or revisit. All use the same condition language;
/// a revisit condition signals that a deferred item should be looked at again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    Close,
    Revisit,
    Ready,
}

impl Use {
    /// The item's predicate to the condition.
    pub(super) fn predicate(self) -> &'static str {
        match self {
            Use::Close => v::CLOSE_WHEN,
            Use::Revisit => v::REVISIT_WHEN,
            Use::Ready => v::READY_WHEN,
        }
    }

    /// The word in the condition's IRI and in `when=`.
    pub(super) fn word(self) -> &'static str {
        match self {
            Use::Close => "close",
            Use::Revisit => "revisit",
            Use::Ready => "ready",
        }
    }

    /// A published query, written for the close condition, made about this use: the item's
    /// `closeWhen` becomes the selected condition predicate, and nothing else changes.
    pub(super) fn swap(self, text: &str) -> String {
        match self {
            Use::Close => text.to_string(),
            Use::Ready => text
                .replace("ledger:closeWhen", "ledger:readyWhen")
                .replace(v::CLOSE_WHEN, v::READY_WHEN),
            Use::Revisit => text
                .replace("ledger:closeWhen", "ledger:revisitWhen")
                .replace(v::CLOSE_WHEN, v::REVISIT_WHEN),
        }
    }
}

/// `when=`: `close` (the default), `ready`, or `revisit`.
fn parse_when(inv: &Invocation<'_>) -> Result<Use> {
    match inv.optional_str("when")?.map(str::trim) {
        None | Some("") | Some("close") => Ok(Use::Close),
        Some("revisit") => Ok(Use::Revisit),
        Some("ready") => Ok(Use::Ready),
        Some(other) => Err(Error::InvalidArgument {
            name: "when".to_string(),
            detail: format!(
                "`{other}` is not a condition's use; send when=close, when=ready or when=revisit. Nothing \
                 was written."
            ),
        }),
    }
}

fn when_arg() -> ArgSpec {
    ArgSpec::new("when")
        .summary("Which condition: `close` (the default), `ready`, or `revisit`.")
        .class(v::ext::XSD_STRING)
        .one_of(["close", "revisit", "ready"])
        .default_value("close")
        .optional()
}

// ------------------------------------------------------------------------ reading

/// A condition as stored.
#[derive(Clone, Debug)]
pub(super) struct Stored {
    pub(super) iri: String,
    pub(super) overridable: bool,
    pub(super) requirements: Vec<StoredRequirement>,
}

/// One requirement as stored.
#[derive(Clone, Debug, Default)]
pub(super) struct StoredRequirement {
    pub(super) iri: String,
    pub(super) number: usize,
    pub(super) label: String,
    pub(super) link: Option<String>,
    pub(super) party_label: Option<String>,
    pub(super) principals: Vec<String>,
    pub(super) kinds: Vec<String>,
    pub(super) min: u64,
}

/// `item`'s condition of this use, or `None`.
pub(super) async fn load_use(
    client: &StoreClient<'_, '_>,
    item: &str,
    when: Use,
) -> Result<Option<Stored>> {
    let rows = client
        .select(&format!(
            "SELECT ?c ?over ?r ?label ?link ?plabel ?principal ?kind ?min WHERE {{ {} }}",
            client.in_graph(&format!(
                "<{item}> <{close_when}> ?c . OPTIONAL {{ ?c <{over}> ?over }} \
                 OPTIONAL {{ ?c <{requires}> ?r . \
                   OPTIONAL {{ ?r <{label}> ?label }} OPTIONAL {{ ?r <{link}> ?link }} \
                   OPTIONAL {{ ?r <{plabel}> ?plabel }} OPTIONAL {{ ?r <{principal}> ?principal }} \
                   OPTIONAL {{ ?r <{kind}> ?kind }} OPTIONAL {{ ?r <{min}> ?min }} }}",
                close_when = when.predicate(),
                over = v::OVERRIDABLE,
                requires = v::REQUIRES,
                label = v::ext::LABEL,
                link = v::PARTY_LINK,
                plabel = v::PARTY_LABEL,
                principal = v::PARTY_PRINCIPAL,
                kind = v::EVIDENCE_KIND,
                min = v::MIN_PARTIES,
            ))
        ))
        .await?;
    let Some(first) = rows.first() else {
        return Ok(None);
    };
    let value = |row: &sparql::Row, name: &str| row.get(name).map(|b| b.value.clone());
    let mut stored = Stored {
        iri: value(first, "c").unwrap_or_default(),
        overridable: when == Use::Close,
        requirements: Vec::new(),
    };
    for row in &rows {
        if value(row, "over").as_deref() == Some("false") {
            stored.overridable = false;
        }
        let Some(r) = value(row, "r") else { continue };
        let index = match stored.requirements.iter().position(|req| req.iri == r) {
            Some(index) => index,
            None => {
                let number = r
                    .rsplit(':')
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                stored.requirements.push(StoredRequirement {
                    iri: r.clone(),
                    number,
                    min: 1,
                    ..StoredRequirement::default()
                });
                stored.requirements.len() - 1
            }
        };
        let req = &mut stored.requirements[index];
        if let Some(label) = value(row, "label") {
            req.label = label;
        }
        if let Some(link) = value(row, "link") {
            req.link = Some(link);
        }
        if let Some(label) = value(row, "plabel") {
            req.party_label = Some(label);
        }
        if let Some(principal) = value(row, "principal") {
            if !req.principals.contains(&principal) {
                req.principals.push(principal);
            }
        }
        if let Some(kind) = value(row, "kind") {
            if !req.kinds.contains(&kind) {
                req.kinds.push(kind);
            }
        }
        if let Some(min) = row.get("min").and_then(|b| b.as_i64()) {
            req.min = min.max(1) as u64;
        }
    }
    stored.requirements.sort_by_key(|req| req.number);
    for req in &mut stored.requirements {
        req.principals.sort();
        req.kinds.sort();
    }
    Ok(Some(stored))
}

/// One row of the missing query.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Missing {
    pub(super) requirement: String,
    pub(super) party: Option<String>,
    pub(super) why: String,
    pub(super) kind: Option<String>,
    principal: bool,
    withdrawn: bool,
    class: Class,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    #[default]
    Waiting,
    NeedsAPerson,
}

impl Class {
    fn term(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::NeedsAPerson => "needs-a-person",
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::NeedsAPerson => "needs a person",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Met,
    Waiting,
    Stuck,
}

impl State {
    fn of(rows: &[Missing]) -> Self {
        if rows.is_empty() {
            Self::Met
        } else if rows.iter().all(|row| row.class == Class::NeedsAPerson) {
            Self::Stuck
        } else {
            Self::Waiting
        }
    }

    fn term(self) -> &'static str {
        match self {
            Self::Met => "met",
            Self::Waiting => "waiting",
            Self::Stuck => "stuck",
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::Met => "met",
            Self::Waiting => "is waiting",
            Self::Stuck => "cannot be met as things stand",
        }
    }
}

impl Missing {
    fn from_row(row: &crate::sparql::Row) -> Option<Self> {
        let value = |key| row.get(key).map(|b| b.value.clone());
        let yes = |key| row.get(key).is_some_and(|b| b.value == "true");
        Some(Self {
            requirement: value("req").unwrap_or_default(),
            party: value("party"),
            why: value("why")?,
            kind: value("kind"),
            principal: yes("principal"),
            withdrawn: yes("withdrawn"),
            class: Class::default(),
        })
    }
}

/// The only classification of gaps. A transient or unrecognized reason never claims
/// that work has stopped. A shortage can make progress as long as a party is still waiting.
fn classify(rows: &mut [Missing], kinds: &[EvidenceKind]) {
    for row in rows.iter_mut() {
        row.class = match row.why.as_str() {
            "closed, not done" | "in another ledger" | crate::condition::OLDER_MIRROR => {
                Class::NeedsAPerson
            }
            "not acknowledged" if row.withdrawn => Class::NeedsAPerson,
            "evidence missing"
                if !row.principal
                    || row
                        .kind
                        .as_ref()
                        .is_some_and(|iri| !kinds.iter().any(|kind| kind.iri() == *iri)) =>
            {
                Class::NeedsAPerson
            }
            _ => Class::Waiting,
        };
    }
    let in_progress: std::collections::BTreeSet<_> = rows
        .iter()
        .filter(|row| row.party.is_some() && row.class == Class::Waiting)
        .map(|row| row.requirement.clone())
        .collect();
    for row in rows {
        if row.why == "too few parties" && !in_progress.contains(&row.requirement) {
            row.class = Class::NeedsAPerson;
        }
    }
}

/// The `?why` of the missing query's last branch: a list read before it ran is no longer whole.
pub(super) const CHANGED: &str = "changed since it was read";

/// How many times a read of the missing query is made again when something was written between
/// its lists and itself.
const LIST_ATTEMPTS: usize = 4;

/// The lists the missing query names for `item`, read through the published `lists.rq`.
pub(super) async fn lists(client: &StoreClient<'_, '_>, item: &str) -> Result<cond::Lists> {
    lists_use(client, item, Use::Close).await
}

/// [`lists`] for the condition of this use.
pub(super) async fn lists_use(
    client: &StoreClient<'_, '_>,
    item: &str,
    when: Use,
) -> Result<cond::Lists> {
    let rows = client
        .select(&when.swap(&cond::lists_query(&client.ledger().graph(), item)?))
        .await?;
    let mut lists = cond::Lists::default();
    for row in &rows {
        if let (Some(list), Some(iri)) = (row.get("list"), row.get("iri")) {
            lists.push(&list.value, &iri.value)?;
        }
    }
    Ok(lists)
}

async fn removal_lists(client: &StoreClient<'_, '_>, item: &str, when: Use) -> Result<cond::Lists> {
    if when == Use::Close {
        return lists(client, item).await;
    }
    let mut lists = cond::Lists::default();
    if let Some(stored) = load_use(client, item, when).await? {
        lists.push("conditions", &stored.iri)?;
        for req in stored.requirements {
            lists.push("requirements", &req.iri)?;
        }
    }
    Ok(lists)
}

/// ★ **A check too large to send** (ledger #4825, the second review of PR 175). The missing
/// query lists the item's parties and their records in its own text, so an item with very many
/// parties makes a check longer than the host's bound ([`Checking::query_bytes`], at most the
/// store's own limit). The ledger measures the text before sending it and answers in its own
/// sentence, never the store's: the item's detail says the condition cannot be checked, and
/// everything that needs the answer is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TooMany {
    /// The items linked to the item, here or in another ledger.
    pub(super) linked: usize,
    /// The host's bound, in bytes.
    pub(super) bound: usize,
}

/// What to do about a condition that cannot be checked.
const TOO_MANY_REMEDY: &str = "Unlink the items that are not its parties, or remove the \
                               condition under the write grant and check its parties by hand.";

impl TooMany {
    /// Why, as a clause.
    fn because(&self) -> String {
        format!(
            "the {} {} linked to it and their records are more than one check holds within this \
             host's bound of {} bytes of SPARQL",
            self.linked,
            if self.linked == 1 { "item" } else { "items" },
            self.bound
        )
    }

    /// The refusal of a read that needs the answer: the condition's faces and `met`.
    pub(super) fn read(&self, short: &str) -> Error {
        Error::Conflict(format!(
            "{short}'s close condition cannot be checked: {}. {TOO_MANY_REMEDY}",
            self.because()
        ))
    }

    /// The refusal of an acknowledgment, before anything is written.
    pub(super) fn acknowledgment(&self, short: &str) -> Error {
        Error::Conflict(format!(
            "The acknowledgment on {short} was not recorded: its close condition cannot be \
             checked, because {}. Nothing was written. {TOO_MANY_REMEDY}",
            self.because()
        ))
    }

    /// The refusal of a `done` close, before anything is written.
    pub(super) fn close(&self, short: &str) -> Error {
        Error::Conflict(format!(
            "{short} was not closed: its close condition cannot be checked, because {}. Nothing \
             was written. {TOO_MANY_REMEDY}",
            self.because()
        ))
    }

    /// The item detail's line.
    pub(super) fn line(&self, ledger: &Ledger, item: &Item) -> String {
        format!(
            "close condition: cannot be checked, because {}; see {}\n",
            self.because(),
            resource_iri(ledger, item)
        )
    }

    /// The JSON detail's words, without the remedy.
    pub(super) fn words(&self) -> String {
        format!("cannot be checked, because {}", self.because())
    }
}

/// The missing query's rows for `item`: empty when its condition holds (or it has none), or
/// [`TooMany`] when its text would pass the host's bound. Made again from fresh lists while
/// something written between the two reads makes them stale.
pub(super) async fn missing(
    client: &StoreClient<'_, '_>,
    item: &str,
    kinds: &Checking,
) -> Result<std::result::Result<Vec<Missing>, TooMany>> {
    missing_use(client, item, kinds, Use::Close).await
}

/// [`missing`] for the condition of this use.
pub(super) async fn missing_use(
    client: &StoreClient<'_, '_>,
    item: &str,
    kinds: &Checking,
    when: Use,
) -> Result<std::result::Result<Vec<Missing>, TooMany>> {
    let mut out = Vec::new();
    for _ in 0..LIST_ATTEMPTS {
        let lists = lists_use(client, item, when).await?;
        let text = when.swap(&cond::missing_query(
            &client.ledger().graph(),
            item,
            kinds,
            &lists,
        )?);
        if text.len() > kinds.query_bytes {
            return Ok(Err(TooMany {
                linked: lists.linked(),
                bound: kinds.query_bytes,
            }));
        }
        let rows = client.select(&text).await?;
        out = rows.iter().filter_map(Missing::from_row).collect();
        if !out.iter().any(|row| row.why == CHANGED) {
            break;
        }
    }
    out.sort();
    out.dedup();
    classify(&mut out, kinds);
    Ok(Ok(out))
}

async fn missing_for(
    client: &StoreClient<'_, '_>,
    item: &str,
    kinds: &Checking,
    when: Use,
) -> Result<std::result::Result<Vec<Missing>, TooMany>> {
    if when == Use::Close {
        return missing(client, item, kinds).await;
    }
    let rows = client
        .select(&cond::ready_missing_query(
            &client.ledger().graph(),
            Some(item),
            kinds,
        )?)
        .await?;
    let mut out: Vec<_> = rows.iter().filter_map(Missing::from_row).collect();
    classify(&mut out, kinds);
    Ok(Ok(out))
}

/// One party of a requirement, as the faces show it.
#[derive(Clone, Debug)]
pub(super) struct Party {
    pub(super) iri: String,
    /// `#14`, `cli`'s IRI, or the principal.
    pub(super) display: String,
    pub(super) title: Option<String>,
    pub(super) reason: Option<String>,
    /// The ledger it is in, when not this one.
    pub(super) away: Option<String>,
    /// The closes and acknowledgments that count.
    pub(super) by: Vec<String>,
    /// When the latest standing acknowledgment was made.
    pub(super) at: Option<String>,
}

/// Every party of each item-party requirement, by requirement IRI.
async fn item_parties(
    client: &StoreClient<'_, '_>,
    item: &str,
    when: Use,
) -> Result<BTreeMap<String, Vec<Party>>> {
    let rows = client
        .select(&when.swap(&format!(
            "PREFIX ledger: <{ns}> SELECT DISTINCT ?req ?party ?number ?title ?reason ?away ?close WHERE {{ {} }}",
            client.in_graph(&format!(
                "<{item}> <{edge}> ?c . ?c ledger:requires ?req . \
                 {{ ?req ledger:partyLink ?link . OPTIONAL {{ ?req ledger:partyLabel ?label }} \
                   {{ ?req ledger:partyLink ledger:parent . ?party ledger:parent <{item}> }} \
                   UNION {{ ?req ledger:partyLink ledger:blocks . ?party ledger:blocks <{item}> }} \
                   UNION {{ ?req ledger:partyLink ledger:related . ?party ledger:related <{item}> }} \
                   UNION {{ ?req ledger:partyLink ledger:related . <{item}> ledger:related ?party }} \
                   FILTER(!BOUND(?label) || EXISTS {{ ?party ledger:label ?label }}) \
                   OPTIONAL {{ ?party ledger:number ?number }} \
                   OPTIONAL {{ ?party <{title}> ?title }} \
                   OPTIONAL {{ ?party ledger:status ledger:closed ; ledger:closedReason ?reason }} \
                   OPTIONAL {{ ?close a ledger:StatusEvent ; ledger:onItem ?party ; \
                                 ledger:status ledger:closed ; ledger:eventSequence ?seq . \
                               FILTER NOT EXISTS {{ ?later a ledger:StatusEvent ; \
                                 ledger:onItem ?party ; ledger:eventSequence ?after . \
                                 FILTER(?after > ?seq) }} }} }} \
                 UNION {{ ?req ledger:partyLink ?link . \
                   {{ ?m a ledger:Mirror ; ledger:onItem <{item}> ; ledger:linkType ?link ; \
                        ledger:mirrorOf ?party ; ledger:linkPresent true . \
                      OPTIONAL {{ ?m ledger:subjectOpen false ; \
                                    ledger:subjectClosedReason ?reason }} \
                      OPTIONAL {{ ?m ledger:subjectOpen false ; ledger:subjectEvidence ?close }} }} \
                   UNION {{ ?req ledger:partyLink ledger:related . ?k a ledger:Link ; \
                        ledger:onItem <{item}> ; ledger:linkType ledger:related ; \
                        ledger:linkTarget ?party }} \
                   BIND(true AS ?away) }}",
                title = v::ext::TITLE,
                edge = when.predicate(),
            )),
            ns = v::LEDGER_NS,
        )))
        .await?;
    let ledger = client.ledger();
    let mut by: BTreeMap<String, Vec<Party>> = BTreeMap::new();
    for row in &rows {
        let (Some(req), Some(party)) = (row.get("req"), row.get("party")) else {
            continue;
        };
        let list = by.entry(req.value.clone()).or_default();
        // A party in another ledger shows each evidence IRI its mirror carries, one per row.
        if let Some(known) = list.iter_mut().find(|p| p.iri == party.value) {
            if let Some(close) = row.get("close").filter(|_| row.get("away").is_some()) {
                if !known.by.contains(&close.value) {
                    known.by.push(close.value.clone());
                    known.by.sort();
                }
            }
            continue;
        }
        let away = row
            .get("away")
            .map(|_| Ledger::of_subject(&party.value).map(|l| l.name().to_string()))
            .map(|name| name.unwrap_or_else(|| "another".to_string()));
        let display = match row.get("number").and_then(|b| b.as_i64()) {
            Some(number) if away.is_none() => ledger.number(number),
            _ => party.value.clone(),
        };
        list.push(Party {
            iri: party.value.clone(),
            display,
            title: row.get("title").map(|b| b.value.clone()),
            reason: row
                .get("reason")
                .and_then(|b| v::close_reason_name(&b.value))
                .map(str::to_string),
            away,
            by: row
                .get("close")
                .map(|b| b.value.clone())
                .into_iter()
                .collect(),
            at: None,
        });
    }
    for list in by.values_mut() {
        list.sort_by_key(|p| {
            (
                p.away.is_some(),
                p.display
                    .trim_start_matches(|c: char| c != '#')
                    .trim_start_matches('#')
                    .parse::<i64>()
                    .unwrap_or(i64::MAX),
                p.iri.clone(),
            )
        });
    }
    Ok(by)
}

/// The standing acknowledgments of each requirement, by `(requirement, committer)`: their IRIs
/// and the latest one's time.
async fn acknowledgments(
    client: &StoreClient<'_, '_>,
    item: &str,
    when: Use,
) -> Result<BTreeMap<(String, String), (Vec<String>, String)>> {
    let rows = client
        .select(&when.swap(&format!(
            "PREFIX ledger: <{ns}> SELECT ?req ?who ?ack ?at WHERE {{ {} }} ORDER BY ?at ?ack",
            client.in_graph(&format!(
                "<{item}> <{edge}> ?c . ?c ledger:requires ?req . \
                 ?ack a ledger:Acknowledgment ; ledger:acknowledges ?req ; ledger:committer ?who . \
                 OPTIONAL {{ ?ack ledger:committedAt ?at }} \
                 FILTER NOT EXISTS {{ ?w ledger:withdraws ?ack ; ledger:committer ?who }}",
                edge = when.predicate(),
            )),
            ns = v::LEDGER_NS,
        )))
        .await?;
    let mut by: BTreeMap<(String, String), (Vec<String>, String)> = BTreeMap::new();
    for row in &rows {
        let (Some(req), Some(who), Some(ack)) = (row.get("req"), row.get("who"), row.get("ack"))
        else {
            continue;
        };
        let entry = by
            .entry((req.value.clone(), who.value.clone()))
            .or_default();
        entry.0.push(ack.value.clone());
        if let Some(at) = row.get("at") {
            entry.1 = at.value.clone();
        }
    }
    Ok(by)
}

/// A party's status, as a word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Done,
    Open,
    NotDone,
    EvidenceMissing(Vec<String>),
    NotAcknowledged,
    Away,
    /// In another ledger, behind a mirror an older release wrote (ledger #5136).
    OlderMirror,
}

impl Status {
    fn json(&self) -> &'static str {
        match self {
            Status::Done => "done",
            Status::Open => "open",
            Status::NotDone => "not-done",
            Status::EvidenceMissing(_) => "evidence-missing",
            Status::NotAcknowledged => "not-acknowledged",
            Status::Away => "in-another-ledger",
            Status::OlderMirror => "older-mirror",
        }
    }
}

/// What a condition looks like now: everything the faces and the refusals say.
pub(super) struct Report {
    pub(super) stored: Stored,
    /// Set when the check would pass the host's bound: then nothing below is known.
    pub(super) too_many: Option<TooMany>,
    pub(super) rows: Vec<Missing>,
    pub(super) parties: BTreeMap<String, Vec<(Party, Status)>>,
}

impl Report {
    pub(super) fn met(&self) -> bool {
        self.too_many.is_none() && self.rows.is_empty()
    }

    fn state(&self) -> State {
        State::of(&self.rows)
    }

    fn requirement_met(&self, req: &StoredRequirement) -> bool {
        !self.rows.iter().any(|row| row.requirement == req.iri)
    }

    fn too_few(&self, req: &StoredRequirement) -> bool {
        self.rows
            .iter()
            .any(|row| row.requirement == req.iri && row.why == "too few parties")
    }

    /// Each party the missing query named, distinct, in order.
    pub(super) fn missing_parties(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for req in &self.stored.requirements {
            for (party, status) in self.parties.get(&req.iri).into_iter().flatten() {
                if *status != Status::Done && !out.contains(&party.iri) {
                    out.push(party.iri.clone());
                }
            }
        }
        out
    }
}

/// Read `item`'s close condition and what it still misses; `None` when it has none.
pub(super) async fn report(
    client: &StoreClient<'_, '_>,
    item: &str,
    kinds: &Checking,
) -> Result<Option<Report>> {
    report_for(client, item, kinds, Use::Close).await
}

pub(super) async fn report_use(
    client: &StoreClient<'_, '_>,
    item: &str,
    kinds: &Checking,
    when: Use,
) -> Result<Option<Report>> {
    if when != Use::Revisit {
        return report_for(client, item, kinds, when).await;
    }
    let Some(stored) = load_use(client, item, when).await? else {
        return Ok(None);
    };
    build_report(client, item, kinds, when, stored).await
}

pub(super) async fn report_for(
    client: &StoreClient<'_, '_>,
    item: &str,
    kinds: &Checking,
    when: Use,
) -> Result<Option<Report>> {
    let Some(stored) = load_use(client, item, when).await? else {
        return Ok(None);
    };
    build_report(client, item, kinds, when, stored).await
}

async fn build_report(
    client: &StoreClient<'_, '_>,
    item: &str,
    kinds: &Checking,
    when: Use,
    stored: Stored,
) -> Result<Option<Report>> {
    let result = if when == Use::Revisit {
        missing_use(client, item, kinds, when).await?
    } else {
        missing_for(client, item, kinds, when).await?
    };
    let rows = match result {
        Ok(rows) => rows,
        Err(too_many) => {
            return Ok(Some(Report {
                stored,
                too_many: Some(too_many),
                rows: Vec::new(),
                parties: BTreeMap::new(),
            }))
        }
    };
    let items = item_parties(client, item, when).await?;
    let acks = acknowledgments(client, item, when).await?;
    let mut parties = BTreeMap::new();
    for req in &stored.requirements {
        let mut list = Vec::new();
        let status_of = |party: &str| -> Status {
            let mine: Vec<&Missing> = rows
                .iter()
                .filter(|row| row.requirement == req.iri && row.party.as_deref() == Some(party))
                .collect();
            if mine.iter().any(|row| row.why == "in another ledger") {
                Status::Away
            } else if mine
                .iter()
                .any(|row| row.why == crate::condition::OLDER_MIRROR)
            {
                Status::OlderMirror
            } else if mine.iter().any(|row| row.why == "open") {
                Status::Open
            } else if mine.iter().any(|row| row.why == "closed, not done") {
                Status::NotDone
            } else if mine.iter().any(|row| row.why == "not acknowledged") {
                Status::NotAcknowledged
            } else if mine.iter().any(|row| row.why == "evidence missing") {
                Status::EvidenceMissing(mine.iter().filter_map(|row| row.kind.clone()).collect())
            } else {
                Status::Done
            }
        };
        if req.link.is_some() {
            for party in items.get(&req.iri).cloned().unwrap_or_default() {
                let status = status_of(&party.iri);
                list.push((party, status));
            }
        } else {
            for principal in &req.principals {
                let standing = acks.get(&(req.iri.clone(), principal.clone()));
                let party = Party {
                    iri: principal.clone(),
                    display: principal.clone(),
                    title: None,
                    reason: None,
                    away: None,
                    by: standing.map(|(iris, _)| iris.clone()).unwrap_or_default(),
                    at: standing
                        .map(|(_, at)| at.clone())
                        .filter(|at| !at.is_empty()),
                };
                list.push((party, status_of(principal)));
            }
        }
        parties.insert(req.iri.clone(), list);
    }
    Ok(Some(Report {
        stored,
        too_many: None,
        rows,
        parties,
    }))
}

// ------------------------------------------------------------------------ words

/// A kind in words: its label, or, for one this host does not register, its name and that.
fn kind_words(kind: &str, kinds: &[EvidenceKind]) -> String {
    match kinds.iter().find(|k| k.iri() == kind) {
        Some(k) => k.label().to_string(),
        None => format!(
            "evidence of the kind {}, which this host does not register",
            kind.strip_prefix(cond::KIND_PREFIX).unwrap_or(kind)
        ),
    }
}

fn kinds_words(list: &[String], kinds: &[EvidenceKind]) -> String {
    // In the host's registration order, unregistered kinds last.
    let mut list: Vec<&String> = list.iter().collect();
    list.sort_by_key(|k| {
        (
            kinds
                .iter()
                .position(|known| &known.iri() == *k)
                .unwrap_or(usize::MAX),
            k.to_string(),
        )
    });
    let words: Vec<String> = list.iter().map(|k| kind_words(k, kinds)).collect();
    cond::in_words(&words.iter().map(String::as_str).collect::<Vec<_>>())
}

/// The first letter in upper case, for a requirement's label opening a sentence.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// One party's line on the plain face, after its two-space indent.
fn party_line(
    report: &Report,
    req: &StoredRequirement,
    party: &Party,
    status: &Status,
    kinds: &[EvidenceKind],
) -> String {
    let name = match &party.title {
        Some(title) if party.away.is_none() => format!("{} {title}", party.display),
        _ => party.display.clone(),
    };
    let with = if req.kinds.is_empty() {
        String::new()
    } else {
        format!(", with {}", kinds_words(&req.kinds, kinds))
    };
    let what = match status {
        Status::Done if req.link.is_some() => format!("done{with}"),
        Status::Done => match &party.at {
            Some(at) => format!("acknowledged at {at}{with}"),
            None => format!("acknowledged{with}"),
        },
        Status::Open => "open".to_string(),
        Status::NotDone => format!(
            "closed {}, not done",
            party.reason.as_deref().unwrap_or("with no reason recorded")
        ),
        Status::EvidenceMissing(missing) if req.link.is_some() => {
            format!("closed done, but without {}", kinds_words(missing, kinds))
        }
        Status::EvidenceMissing(missing) => match &party.at {
            Some(at) => format!(
                "acknowledged at {at}, but without {}",
                kinds_words(missing, kinds)
            ),
            None => format!("acknowledged, but without {}", kinds_words(missing, kinds)),
        },
        Status::NotAcknowledged => "has not acknowledged".to_string(),
        Status::Away => format!(
            "in the ledger {}; its close evidence is not mirrored here",
            party.away.as_deref().unwrap_or("another")
        ),
        Status::OlderMirror => {
            let words = crate::condition::older_mirror_words("", party.away.as_deref());
            words
                .trim_start()
                .strip_prefix("is ")
                .unwrap_or(&words)
                .to_string()
        }
    };
    let mut rows = report
        .rows
        .iter()
        .filter(|row| row.requirement == req.iri && row.party.as_deref() == Some(&party.iri))
        .peekable();
    if rows.peek().is_some_and(|row| row.withdrawn) {
        return format!(
            "{name}: withdrew its acknowledgment and has not acknowledged again (needs a person)."
        );
    }
    let classes: std::collections::BTreeSet<_> = rows.map(|row| row.class).collect();
    let qualifier = match classes.len() {
        0 => String::new(),
        1 => format!(" ({})", classes.first().expect("one class").words()),
        _ => " (waiting for some evidence and needs a person for the rest)".into(),
    };
    format!("{name}: {what}{qualifier}.")
}

/// What one party still lacks, for a refusal: `#15 is open`.
fn party_clause(
    req: &StoredRequirement,
    party: &Party,
    status: &Status,
    kinds: &[EvidenceKind],
) -> String {
    let who = &party.display;
    match status {
        Status::Done => format!("{who} is done"),
        Status::Open => format!("{who} is open"),
        Status::NotDone => format!(
            "{who} is closed {}, not done",
            party.reason.as_deref().unwrap_or("with no reason recorded")
        ),
        Status::EvidenceMissing(missing) if req.link.is_some() => {
            format!(
                "{who} is closed done without {}",
                kinds_words(missing, kinds)
            )
        }
        Status::EvidenceMissing(missing) => {
            format!("{who} acknowledged without {}", kinds_words(missing, kinds))
        }
        Status::NotAcknowledged => format!("{who} has not acknowledged"),
        Status::Away => format!(
            "{who} is in the ledger {}; its close evidence is not mirrored here",
            party.away.as_deref().unwrap_or("another")
        ),
        Status::OlderMirror => crate::condition::older_mirror_words(who, party.away.as_deref()),
    }
}

/// The parties count of a requirement: `2 of 3 parties done, at least 3 needed`.
fn count_words(report: &Report, req: &StoredRequirement) -> String {
    let list = report
        .parties
        .get(&req.iri)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let done = list.iter().filter(|(_, s)| *s == Status::Done).count();
    let n = list.len();
    let noun = if n == 1 { "party" } else { "parties" };
    if req.link.is_some() && report.too_few(req) {
        format!("{done} of {n} {noun} done, at least {} needed", req.min)
    } else {
        format!("{done} of {n} {noun} done")
    }
}

/// Every requirement that is not met, and what each lacks: the middle of a refusal.
pub(super) fn missing_sentences(report: &Report, kinds: &[EvidenceKind]) -> String {
    let mut out = Vec::new();
    for req in &report.stored.requirements {
        if report.requirement_met(req) {
            continue;
        }
        let mut clauses: Vec<String> = Vec::new();
        if report.too_few(req) {
            let n = report.parties.get(&req.iri).map(Vec::len).unwrap_or(0);
            clauses.push(format!(
                "it has {n} {} and needs at least {}",
                if n == 1 { "party" } else { "parties" },
                req.min
            ));
        }
        for (party, status) in report.parties.get(&req.iri).into_iter().flatten() {
            if *status != Status::Done {
                clauses.push(party_clause(req, party, status, kinds));
            }
        }
        out.push(format!(
            "{}: {}.",
            capitalized(&req.label),
            clauses.join("; ")
        ));
    }
    out.join(" ")
}

/// The resource IRI of `item`'s condition: what a refusal says to read.
pub(super) fn resource_iri(ledger: &Ledger, item: &Item) -> String {
    ledger.resource(&format!("item:{}:condition", item.number))
}

/// The plain face.
fn plain_face(
    short: &str,
    close: Option<&Report>,
    ready: Option<&Report>,
    kinds: &[EvidenceKind],
) -> String {
    let mut text = format!(
        "{short}: {} {}\n",
        close
            .map(|r| summary(r, Use::Close))
            .unwrap_or_else(|| "no close condition.".to_string()),
        ready
            .map(|r| summary(r, Use::Ready))
            .unwrap_or_else(|| "No ready condition.".to_string()),
    );
    for (report, heading) in [
        (close, "Close requirements:"),
        (ready, "Ready requirements:"),
    ] {
        if let Some(report) = report {
            if ready.is_some() {
                text.push_str(heading);
                text.push('\n');
            }
            if !report.rows.iter().any(|row| row.why == CHANGED) {
                requirement_lines(&mut text, report, kinds);
            }
        }
    }
    text
}

fn summary(report: &Report, when: Use) -> String {
    let total = report.stored.requirements.len();
    let met = report
        .stored
        .requirements
        .iter()
        .filter(|req| report.requirement_met(req))
        .count();
    let use_name = if when == Use::Close { "close" } else { "Ready" };
    if report.rows.iter().any(|row| row.why == CHANGED) {
        return format!("{use_name} condition is waiting while its records change. Read it again.");
    }
    format!(
        "{use_name} condition {}; {met} of {total} {} met.{}",
        if when == Use::Close {
            report.state().words()
        } else if report.met() {
            "met"
        } else {
            "not met"
        },
        if total == 1 {
            "requirement"
        } else {
            "requirements"
        },
        if when == Use::Close && !report.stored.overridable {
            " It does not allow an override."
        } else {
            ""
        },
    )
}

fn requirement_lines(text: &mut String, report: &Report, kinds: &[EvidenceKind]) {
    for req in &report.stored.requirements {
        text.push_str(&format!(
            "requirement {}, {}: {}; {}{}.\n",
            req.number,
            req.label,
            if report.requirement_met(req) {
                "met"
            } else {
                "not met"
            },
            count_words(report, req),
            match report
                .rows
                .iter()
                .find(|row| row.requirement == req.iri && row.why == "too few parties")
            {
                Some(row) => format!(" ({})", row.class.words()),
                None => String::new(),
            }
        ));
        for (party, status) in report.parties.get(&req.iri).into_iter().flatten() {
            text.push_str(&format!(
                "  {}\n",
                party_line(report, req, party, status, kinds)
            ));
        }
    }
}

fn json_face(
    item: &Item,
    ledger: &Ledger,
    close: Option<&Report>,
    ready: Option<&Report>,
) -> serde_json::Value {
    let component = |report: &Report, when: Use| {
        let mut value = serde_json::json!({
            "iri": report.stored.iri,
            "met": report.met(),
            "state": report.state().term(),
            "missing": report.rows.iter().map(|row| serde_json::json!({
                "requirement": (!row.requirement.is_empty()).then_some(&row.requirement),
                "party": row.party,
                "why": row.why,
                "kind": row.kind,
                "class": row.class.term(),
            })).collect::<Vec<_>>(),
            "requirements": report.stored.requirements.iter().map(|req| serde_json::json!({
                "number": req.number,
                "iri": req.iri,
                "label": req.label,
                "met": report.requirement_met(req),
                "link": req.link.as_deref().and_then(|l| v::LINK_TYPES.iter().find(|(_, iri)| *iri == l)).map(|(short, _)| *short),
                "party_label": req.party_label,
                "min_parties": req.link.as_ref().map(|_| req.min),
                "evidence_kinds": req.kinds,
                "parties": report.parties.get(&req.iri).into_iter().flatten().map(|(party, status)| serde_json::json!({
                    "party": party.iri,
                    "display": party.display,
                    "status": status.json(),
                    "missing_kinds": match status { Status::EvidenceMissing(k) => k.clone(), _ => Vec::new() },
                    "by": party.by,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        });
        if when == Use::Close {
            value["overridable"] = serde_json::Value::Bool(report.stored.overridable);
        }
        value
    };
    serde_json::json!({
        "schema": json::SCHEMA,
        "ledger": ledger.name(),
        "item": json::item_ref(ledger, item.number, &item.iri),
        "close": close.map(|r| component(r, Use::Close)),
        "ready": ready.map(|r| component(r, Use::Ready)),
    })
}

pub(super) fn condition_triples(graph: &mut Graph, item: &Item, report: &Report, when: Use) {
    let c = named(&report.stored.iri);
    let t =
        |s: &oxrdf::NamedNode, p: &str, o: oxrdf::Term| oxrdf::Triple::new(s.clone(), named(p), o);
    graph.insert(&t(&c, v::ext::TYPE, named(v::CONDITION_CLASS).into()));
    graph.insert(&t(
        &c,
        v::CONDITION_STATE,
        model::plain(report.state().term()),
    ));
    if when == Use::Close {
        graph.insert(&t(
            &c,
            v::OVERRIDABLE,
            oxrdf::Literal::from(report.stored.overridable).into(),
        ));
    } else {
        graph.insert(&t(&named(&item.iri), when.predicate(), c.clone().into()));
    }
    for req in &report.stored.requirements {
        let r = named(&req.iri);
        graph.insert(&t(&c, v::REQUIRES, r.clone().into()));
        graph.insert(&t(&r, v::ext::TYPE, named(v::REQUIREMENT_CLASS).into()));
        graph.insert(&t(
            &r,
            v::ext::LABEL,
            oxrdf::Literal::new_simple_literal(&req.label).into(),
        ));
        if let Some(link) = &req.link {
            graph.insert(&t(&r, v::PARTY_LINK, named(link).into()));
            graph.insert(&t(
                &r,
                v::MIN_PARTIES,
                oxrdf::Literal::from(req.min as i64).into(),
            ));
        }
        if let Some(label) = &req.party_label {
            graph.insert(&t(
                &r,
                v::PARTY_LABEL,
                oxrdf::Literal::new_simple_literal(label).into(),
            ));
        }
        for principal in &req.principals {
            graph.insert(&t(&r, v::PARTY_PRINCIPAL, named(principal).into()));
        }
        for kind in &req.kinds {
            graph.insert(&t(&r, v::EVIDENCE_KIND, named(kind).into()));
        }
    }
    for (n, row) in report.rows.iter().enumerate() {
        let m = named(&format!("{}:missing:{}", report.stored.iri, n + 1));
        graph.insert(&t(&m, v::ext::TYPE, named(v::MISSING_CLASS).into()));
        graph.insert(&t(&m, v::MISSING_ROW_CLASS, model::plain(row.class.term())));
        if !row.requirement.is_empty() {
            graph.insert(&t(
                &m,
                v::MISSING_REQUIREMENT,
                named(&row.requirement).into(),
            ));
        }
        graph.insert(&t(
            &m,
            v::MISSING_WHY,
            oxrdf::Literal::new_simple_literal(&row.why).into(),
        ));
        if let Some(party) = &row.party {
            graph.insert(&t(&m, v::MISSING_PARTY, named(party).into()));
        }
        if let Some(kind) = &row.kind {
            graph.insert(&t(&m, v::EVIDENCE_KIND, named(kind).into()));
        }
    }
}

/// The item detail's labeled line for the selected condition.
pub(super) fn detail_line(
    ledger: &Ledger,
    item: &Item,
    report: &Report,
    when: Use,
    kinds: &[EvidenceKind],
) -> String {
    if let Some(too_many) = &report.too_many {
        return too_many.line(ledger, item);
    }
    let total = report.stored.requirements.len();
    let met = report
        .stored
        .requirements
        .iter()
        .filter(|req| report.requirement_met(req))
        .count();
    let use_name = when.word();
    let why = if when == Use::Ready && !report.met() {
        format!(
            "; waiting on {}",
            missing_sentences(report, kinds)
                .trim_end_matches('.')
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        )
    } else {
        String::new()
    };
    format!(
        "{use_name} condition: {}, {met} of {total} {}{why}; see {}\n",
        if report.met() { "met" } else { "not met" },
        if total == 1 {
            "requirement"
        } else {
            "requirements"
        },
        resource_iri(ledger, item)
    )
}

// ------------------------------------------------------------------- revisit

/// A revisit condition's signal (ledger #4935): met, not met, or cannot be checked, with why.
/// Failure is never reported as met or not met.
#[derive(Clone, Debug)]
pub(crate) enum Signal {
    Met(usize),
    NotMet(String),
    Uncheckable(String),
}

impl Signal {
    /// The words of the item's detail and of the revisit resource.
    pub(crate) fn words(&self) -> String {
        match self {
            Signal::Met(_) => "met".to_string(),
            Signal::NotMet(_) => "not met".to_string(),
            Signal::Uncheckable(why) => format!("cannot be checked, because {why}"),
        }
    }

    /// The JSON faces' object.
    pub(crate) fn json(&self) -> serde_json::Value {
        match self {
            Signal::Met(_) => serde_json::json!({ "signal": "met" }),
            Signal::NotMet(_) => serde_json::json!({ "signal": "not-met" }),
            Signal::Uncheckable(why) => {
                serde_json::json!({ "signal": "cannot-check", "reason": why })
            }
        }
    }
}

/// The variants a revisit condition takes in this release: the close condition's item-party
/// requirement. A principal party acknowledges through the acknowledgment resource, which
/// answers to the close condition only, so a revisit requirement naming principals could never
/// hold: refused, so it is never stored.
fn revisit_variants(declaration: &cond::Declaration) -> std::result::Result<(), String> {
    for (index, req) in declaration.requirements.iter().enumerate() {
        if matches!(req.parties, Parties::Principals(_)) {
            return Err(format!(
                "requirement {} ({}) names principals, and a revisit condition takes only \
                 linked items as parties in this release. Nothing was written.",
                index + 1,
                req.label
            ));
        }
    }
    Ok(())
}

/// `item`'s revisit condition's signal, or `None` when it has none. Evaluated on read from the
/// ledger's own graph, never by `next` and never written back.
pub(crate) async fn revisit_signal(
    client: &StoreClient<'_, '_>,
    item: &str,
    kinds: &Checking,
) -> Result<Option<Signal>> {
    let rows = client
        .select(&format!(
            "SELECT ?c WHERE {{ {} }}",
            client.in_graph(&format!("<{item}> <{}> ?c", v::REVISIT_WHEN))
        ))
        .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    if rows.len() > 1 {
        return Ok(Some(Signal::Uncheckable(format!(
            "the item holds {} revisit conditions where it may hold one",
            rows.len()
        ))));
    }
    let Some(report) = report_use(client, item, kinds, Use::Revisit).await? else {
        return Ok(None);
    };
    if let Some(too_many) = &report.too_many {
        return Ok(Some(Signal::Uncheckable(too_many.because())));
    }
    if report.stored.requirements.is_empty() {
        return Ok(Some(Signal::Uncheckable(
            "it has no requirements".to_string(),
        )));
    }
    for req in &report.stored.requirements {
        if req.link.is_none() {
            return Ok(Some(Signal::Uncheckable(format!(
                "requirement {} names no linked items, the only parties a revisit condition \
                 takes",
                req.number
            ))));
        }
        if let Some(kind) = req
            .kinds
            .iter()
            .find(|k| !kinds.iter().any(|h| h.iri() == **k))
        {
            return Ok(Some(Signal::Uncheckable(format!(
                "requirement {} needs the evidence kind {kind}, which this host does not \
                 register",
                req.number
            ))));
        }
    }
    let total = report.stored.requirements.len();
    if report.met() {
        Ok(Some(Signal::Met(total)))
    } else {
        Ok(Some(Signal::NotMet(missing_sentences(&report, kinds))))
    }
}

/// The revisit condition's plain face.
fn revisit_plain(item: &Item, signal: Option<&Signal>, _kinds: &[EvidenceKind]) -> String {
    let short = item.short();
    match signal {
        None => format!("{short}: no revisit condition.\n"),
        Some(Signal::Met(n)) => {
            format!(
            "{short}: revisit condition met; {n} of {n} {} met. It stays deferred until someone \
             resumes it.\n",
            if *n == 1 { "requirement" } else { "requirements" }
        )
        }
        Some(Signal::NotMet(missing)) => {
            format!("{short}: revisit condition not met. {missing}\n")
        }
        Some(other) => format!("{short}: revisit condition {}.\n", other.words()),
    }
}

// ------------------------------------------------------------------- the resource

/// `urn:iki:ledger:{ledger}:item:{id}:condition`.
#[derive(Clone)]
pub(super) struct ConditionEndpoint {
    pub(super) kinds: Kinds,
    pub(super) participants: Participants,
}

#[async_trait]
impl Endpoint for ConditionEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let need = match inv.request.verb {
            Verb::Source => Need::Read,
            Verb::Sink | Verb::Delete => Need::Write,
            other => return Err(unsupported("ledger-condition", other)),
        };
        let client = StoreClient::new(inv, ledger_for(inv, need)?);
        let id = flight::part_id(inv)?;
        match inv.request.verb {
            Verb::Source if parse_when(inv)? == Use::Revisit => {
                let want = wanted_face(inv, &[PLAIN, JSON])?;
                let item = require_item(&client, id).await?;
                let signal = revisit_signal(&client, &item.iri, &self.kinds).await?;
                let repr = if want == JSON {
                    json_repr(
                        serde_json::to_vec_pretty(&serde_json::json!({
                            "schema": json::SCHEMA,
                            "ledger": client.ledger().name(),
                            "item": json::item_ref(client.ledger(), item.number, &item.iri),
                            "revisit": signal.as_ref().map(Signal::json),
                        }))
                        .map_err(|e| Error::Endpoint(format!("the condition's JSON: {e}")))?,
                    )
                } else {
                    plain(revisit_plain(&item, signal.as_ref(), &self.kinds))
                };
                Ok(cached_in(repr, &client.ledger().graph()))
            }
            Verb::Source => {
                let want = wanted_face(inv, &READ_FACES)?;
                let item = require_item(&client, id).await?;
                let close = report(&client, &item.iri, &self.kinds).await?;
                if let Some(too_many) = close.as_ref().and_then(|r| r.too_many.as_ref()) {
                    return Err(too_many.read(&item.short()));
                }
                let ready = report_for(&client, &item.iri, &self.kinds, Use::Ready).await?;
                let graph = client.ledger().graph();
                let repr = if want == JSON {
                    json_repr(
                        serde_json::to_vec_pretty(&json_face(
                            &item,
                            client.ledger(),
                            close.as_ref(),
                            ready.as_ref(),
                        ))
                        .map_err(|e| Error::Endpoint(format!("the condition's JSON: {e}")))?,
                    )
                } else if want == TURTLE {
                    let mut triples = Graph::new();
                    for (report, when) in
                        [(close.as_ref(), Use::Close), (ready.as_ref(), Use::Ready)]
                    {
                        if let Some(report) = report {
                            condition_triples(&mut triples, &item, report, when);
                        }
                    }
                    uncached_face(String::new(), Some(triples), TURTLE)?
                } else {
                    plain(plain_face(
                        &item.short(),
                        close.as_ref(),
                        ready.as_ref(),
                        &self.kinds,
                    ))
                };
                Ok(cached_in(repr, &graph))
            }
            Verb::Sink => self.declare(inv, &client, id).await,
            _ => self.remove(inv, &client, id).await,
        }
    }

    fn name(&self) -> &str {
        "ledger-condition"
    }

    fn describe(&self) -> Description {
        Description::new("ledger-condition")
            .title("An item's close and ready conditions")
            .summary(
                "What done or readiness requires of an item: requirements, each a party set (the items linked \
                 by parent, related or blocks, optionally only those with a label, or a list of \
                 principals) and the evidence kinds each party's part must carry. `close \
                 reason=done` checks the close condition inside its update; `next` checks readiness. The ledger checks \
                 who acknowledged and the FORM of the evidence, never what the evidence says.",
            )
            .verb(Verb::Meta)
            .action(read_action(
                ikigai_core::ActionSpec::new(Verb::Source)
                    .summary(
                        "Each requirement, met or not, each party and what it still lacks. \
                         Needs `urn:cap:ledger:read:{ledger}`.",
                    )
                    .input(ledger_arg("item:{id}:condition"))
                    .input(flight::item_id_input())
                    .input(when_arg())
                    .input(as_arg(&READ_FACES))
                    .output(PLAIN)
                    .output(TURTLE)
                    .output(JSON),
            ))
            .action(write_scopes(
                ikigai_core::ActionSpec::new(Verb::Sink)
                    .summary(
                        "Declare a close or ready condition, replacing only that use: one ledger:Condition in \
                         Turtle, checked against ledger:ConditionShape before anything is \
                         written. Needs `urn:cap:ledger:write:{ledger}`. A host older than this \
                         release may close or offer the item without checking its condition.",
                    )
                    .input(ledger_arg("item:{id}:condition"))
                    .input(flight::item_id_input())
                    .input(when_arg())
                    .input(
                        ArgSpec::new("content")
                            .summary("The condition, as Turtle: one ledger:Condition with its ledger:requires.")
                            .class(v::ext::XSD_STRING),
                    )
                    .output(PLAIN),
                CAP_WRITE,
            ))
            .action(write_scopes(
                ikigai_core::ActionSpec::new(Verb::Delete)
                    .summary(
                        "Remove the selected condition, recorded as an edit. Needs \
                         `urn:cap:ledger:write:{ledger}`.",
                    )
                    .input(ledger_arg("item:{id}:condition"))
                    .input(flight::item_id_input())
                    .input(when_arg())
                    .output(PLAIN),
                CAP_WRITE,
            ))
    }
}

/// Delete `item`'s condition node and its requirements, as operations of a larger update.
///
/// ★ By the IRIs `lists` read (ledger #4825, the first review of PR 175): the nodes are listed
/// in a `VALUES` block in the same group as `?node ?p ?o`, so the store's narrow write door
/// copies those nodes and nothing else, where an unlisted `?r ?p ?o` copied the whole ledger.
/// The selected condition edge goes whatever it names, anchored on the item, so a declaration
/// that lands between the read and this write is unlinked too and the item never holds two.
pub(super) fn removal(
    client: &StoreClient<'_, '_>,
    item: &str,
    lists: &cond::Lists,
    when: Use,
) -> Result<Vec<String>> {
    removal_when(client, item, lists, when, "")
}

/// [`removal`] with `guard`, a graph pattern or `FILTER` read in the same update: nothing is
/// removed unless it holds (a fresh deferral removes an orphaned revisit condition only when
/// the item is not deferred, ledger #4935).
pub(super) fn removal_when(
    client: &StoreClient<'_, '_>,
    item: &str,
    lists: &cond::Lists,
    when: Use,
    guard: &str,
) -> Result<Vec<String>> {
    let listed = |name: &str| -> Result<String> {
        Ok(lists
            .get(name)
            .map(|iri| sparql::iri(iri, name))
            .collect::<Result<Vec<_>>>()?
            .join(" "))
    };
    let nodes = format!("{} {}", listed("requirements")?, listed("conditions")?);
    Ok(vec![
        format!(
            "DELETE {{ {} }} WHERE {{ {} }}",
            client.in_graph("?node ?p ?o"),
            client.in_graph(&format!("VALUES ?node {{ {nodes} }} ?node ?p ?o . {guard}"))
        ),
        format!(
            "DELETE {{ {} }} WHERE {{ {} }}",
            client.in_graph(&format!("<{item}> <{}> ?any", when.predicate())),
            client.in_graph(&format!("<{item}> <{}> ?any . {guard}", when.predicate()))
        ),
    ])
}

impl ConditionEndpoint {
    async fn declare(
        &self,
        inv: &Invocation<'_>,
        client: &StoreClient<'_, '_>,
        id: &str,
    ) -> Result<Representation> {
        let when = parse_when(inv)?;
        let use_name = when.word();
        let content = inv.inline_str("content")?;
        let refuse = |detail: String| Error::InvalidArgument {
            name: "content".to_string(),
            detail,
        };
        let declaration = cond::parse_declaration(content).map_err(refuse)?;
        if when == Use::Ready && declaration.overridable.is_some() {
            return Err(refuse("ledger:overridable is only for close conditions; remove it from the ready condition. Nothing was written.".to_string()));
        }
        cond::check_for_host(&declaration, &self.kinds).map_err(refuse)?;
        if when == Use::Revisit {
            revisit_variants(&declaration).map_err(refuse)?;
        }
        let now = now_ms(inv)?;
        let item = require_item(client, id).await?;
        if when == Use::Revisit && !item.deferred {
            // Resuming removes a revisit condition, so one declared on an item that is not
            // deferred would only be inherited by a later deferral (ledger #4935).
            return Err(Error::InvalidArgument {
                name: "when".to_string(),
                detail: format!(
                    "{} is not deferred, and a revisit condition belongs to a deferral: defer it \
                     first. Nothing was written.",
                    item.short()
                ),
            });
        }
        let who = attribution::resolve(inv, client, self.participants.as_deref(), Dates::None, now)
            .await?;
        let condition = format!(
            "{}:condition:{use_name}:{}",
            item.iri,
            mint_id(client.ledger(), now)?
        );
        let mut triples = format!(
            "<{item}> <{close_when}> <{condition}> .\n\
             <{condition}> <{type_}> <{class}> ; <{on}> <{item}> .\n",
            item = item.iri,
            close_when = when.predicate(),
            type_ = v::ext::TYPE,
            class = v::CONDITION_CLASS,
            on = v::ON_ITEM,
        );
        if when == Use::Close {
            triples.push_str(&format!(
                "<{condition}> <{}> {} .\n",
                v::OVERRIDABLE,
                boolean(declaration.overridable.unwrap_or(true)),
            ));
        }
        if let Some(committer) = &who.committer {
            triples.push_str(&format!(
                "<{condition}> <{}> {} .\n",
                v::COMMITTER,
                sparql::iri(committer, "committer")?
            ));
        }
        triples.push_str(&format!(
            "<{condition}> <{}> {} .\n",
            v::COMMITTED_AT,
            datetime(now)
        ));
        for (index, req) in declaration.requirements.iter().enumerate() {
            let r = format!("{condition}:requirement:{}", index + 1);
            triples.push_str(&format!(
                "<{condition}> <{}> <{r}> .\n<{r}> <{}> <{}> ; <{}> <{}> ; <{}> {} .\n",
                v::REQUIRES,
                v::ext::TYPE,
                v::REQUIREMENT_CLASS,
                v::ON_ITEM,
                item.iri,
                v::ext::LABEL,
                literal(&req.label)
            ));
            match &req.parties {
                Parties::Items { link, label } => {
                    triples.push_str(&format!("<{r}> <{}> <{link}> .\n", v::PARTY_LINK));
                    if let Some(label) = label {
                        triples.push_str(&format!(
                            "<{r}> <{}> {} .\n",
                            v::PARTY_LABEL,
                            literal(label)
                        ));
                    }
                    if let Some(min) = req.min_parties {
                        triples.push_str(&format!(
                            "<{r}> <{}> {} .\n",
                            v::MIN_PARTIES,
                            integer(min as i64)
                        ));
                    }
                }
                Parties::Principals(principals) => {
                    for principal in principals {
                        triples.push_str(&format!(
                            "<{r}> <{}> {} .\n",
                            v::PARTY_PRINCIPAL,
                            sparql::iri(principal, "content")?
                        ));
                    }
                }
            }
            for kind in &req.kinds {
                triples.push_str(&format!(
                    "<{r}> <{}> {} .\n",
                    v::EVIDENCE_KIND,
                    sparql::iri(kind, "content")?
                ));
            }
        }
        let mut ops = vec![edit_event(
            client,
            &item.iri,
            cond::EDIT_CONDITION,
            &who,
            now,
        )?];
        ops.extend(removal(
            client,
            &item.iri,
            &lists_use(client, &item.iri, when).await?,
            when,
        )?);
        ops.push(insert_on_live(client, &[&item.iri], &triples));
        ops.push(revise(client, &item.iri, &condition));
        ops.push(touch_dated(client, &item.iri, now, None, ""));
        guarded_update(client, &[&item.iri], &batch(&ops)).await?;
        let n = declaration.requirements.len();
        if when == Use::Revisit {
            return Ok(plain(format!(
                "declared a revisit condition on {} with {n} {} ({condition}); when it holds, \
                 the item is listed by deferred=triggered and stays deferred\n",
                item.short(),
                if n == 1 {
                    "requirement"
                } else {
                    "requirements"
                },
            )));
        }
        let use_name = when.word();
        let risk = match when { Use::Close => format!("a host older than {FIRST_CHECKING_RELEASE} writing this ledger will close it without checking"), Use::Ready => "a host without ready-condition support can offer or claim this item without checking its ready condition".to_string(), Use::Revisit => unreachable!() };
        Ok(plain(format!(
            "declared a {use_name} condition on {} with {n} {} ({condition}); {risk}\n",
            item.short(),
            if n == 1 {
                "requirement"
            } else {
                "requirements"
            },
        )))
    }

    async fn remove(
        &self,
        inv: &Invocation<'_>,
        client: &StoreClient<'_, '_>,
        id: &str,
    ) -> Result<Representation> {
        let when = parse_when(inv)?;
        let now = now_ms(inv)?;
        let item = require_item(client, id).await?;
        if load_use(client, &item.iri, when).await?.is_none() {
            return Err(Error::NotFound(format!(
                "{} has no {} condition, so there is nothing to remove; nothing was written.",
                item.short(),
                when.word()
            )));
        }
        let who = attribution::resolve(inv, client, self.participants.as_deref(), Dates::None, now)
            .await?;
        let mut ops = vec![edit_event(
            client,
            &item.iri,
            cond::EDIT_UNCONDITION,
            &who,
            now,
        )?];
        ops.extend(removal(
            client,
            &item.iri,
            &removal_lists(client, &item.iri, when).await?,
            when,
        )?);
        ops.push(touch_dated(client, &item.iri, now, None, ""));
        guarded_update(client, &[&item.iri], &batch(&ops)).await?;
        if when == Use::Revisit {
            return Ok(plain(format!(
                "removed the revisit condition from {}; it stays deferred\n",
                item.short()
            )));
        }
        Ok(plain(format!(
            "removed the {} condition from {}; its acknowledgments stay as comments\n",
            when.word(),
            item.short()
        )))
    }
}

/// The `met` and `stuck` Exists resources use the same read, differing only in
/// which computed state they test for.
#[derive(Clone)]
pub(super) struct ConditionExists {
    pub(super) kinds: Kinds,
    pub(super) stuck: bool,
}

#[async_trait]
impl Endpoint for ConditionExists {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        if inv.request.verb != Verb::Exists {
            return Err(unsupported(self.name(), inv.request.verb));
        }
        let client = StoreClient::new(inv, ledger_for(inv, Need::Read)?);
        let id = flight::part_id(inv)?;
        let when = match inv.bindings.get("use").unwrap_or_default() {
            "close" => Use::Close,
            "revisit" => Use::Revisit,
            "ready" => Use::Ready,
            other => {
                return Err(Error::InvalidArgument {
                    name: "use".to_string(),
                    detail: format!(
                        "`{other}` is not a condition's use; ask about close, ready or revisit."
                    ),
                })
            }
        };
        if self.stuck && when != Use::Close {
            return Err(Error::InvalidArgument {
                name: "use".to_string(),
                detail: "`stuck` is available for a close condition; ask about close.".to_string(),
            });
        }
        let item = match require_item(&client, id).await {
            Ok(item) => item,
            Err(Error::NotFound(_)) => {
                return Ok(cached_in(plain("false\n"), &client.ledger().graph()))
            }
            Err(other) => return Err(other),
        };
        if when == Use::Revisit {
            // ★ A revisit condition that cannot be checked is refused, never `false`: failure
            // is not "not met" (ledger #4935).
            let holds = match revisit_signal(&client, &item.iri, &self.kinds).await? {
                None | Some(Signal::NotMet(_)) => false,
                Some(Signal::Met(_)) => true,
                Some(Signal::Uncheckable(why)) => {
                    return Err(Error::Conflict(format!(
                        "{}'s revisit condition cannot be checked, because {why}. Remove it, or \
                         declare it again, under the write grant.",
                        item.short()
                    )))
                }
            };
            return Ok(cached_in(
                plain(if holds { "true\n" } else { "false\n" }),
                &client.ledger().graph(),
            ));
        }
        let matches = if load_use(&client, &item.iri, when).await?.is_none() {
            false
        } else {
            let rows = missing_for(&client, &item.iri, &self.kinds, when)
                .await?
                .map_err(|too_many| too_many.read(&item.short()))?;
            State::of(&rows) == if self.stuck { State::Stuck } else { State::Met }
        };
        Ok(cached_in(
            plain(if matches { "true\n" } else { "false\n" }),
            &client.ledger().graph(),
        ))
    }

    fn name(&self) -> &str {
        if self.stuck {
            "ledger-condition-stuck"
        } else {
            "ledger-condition-met"
        }
    }

    fn describe(&self) -> Description {
        let (title, summary, action, pattern) = if self.stuck {
            (
                "Does the item's close condition need a person?",
                "`true` when the item carries a close condition that cannot be met as things stand. \
                 `false` when the condition is met or waiting, when the item has none, or when \
                 there is no such item. `revisit` and `ready` are refused for this check.",
                "Whether the close condition is stuck.",
                "item:{id}:condition:use:{use}:stuck",
            )
        } else {
            (
                "Does the item's condition hold?",
                "`true` when the item carries the named condition and it holds now; `false` when it \
                 does not hold, when the item has none, and when there is no such item.",
                "Whether the named condition holds.",
                "item:{id}:condition:use:{use}:met",
            )
        };
        Description::new(self.name())
            .title(title)
            .summary(summary)
            .verb(Verb::Meta)
            .action(read_action(
                ikigai_core::ActionSpec::new(Verb::Exists)
                    .summary(action)
                    .input(ledger_arg(pattern))
                    .input(flight::item_id_input())
                    .input(
                        ArgSpec::new("use")
                            .summary(if self.stuck {
                                "`close`; `revisit` and `ready` are refused for this check."
                            } else {
                                "`close`, `ready` or `revisit` (ledger #4935: refused with Conflict when \
                                 it cannot be checked, never false)."
                            })
                            .class(v::ext::XSD_STRING)
                            .one_of(["close", "revisit", "ready"])
                            .binding(),
                    )
                    .output(PLAIN),
            ))
    }
}

/// `urn:iki:ledger:evidence-kind:name:{name}`: a kind this host registers.
#[derive(Clone)]
pub(super) struct EvidenceKindEndpoint {
    pub(super) kinds: Kinds,
}

#[async_trait]
impl Endpoint for EvidenceKindEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let name = inv.bindings.get("name").unwrap_or_default();
        let kind = self.kinds.iter().find(|k| k.name() == name);
        match inv.request.verb {
            Verb::Exists => {
                Ok(plain(if kind.is_some() { "true\n" } else { "false\n" }).cacheable())
            }
            Verb::Source => {
                let want = wanted_face(inv, &FACES)?;
                let kind = kind.ok_or_else(|| {
                    Error::NotFound(format!(
                        "this host registers no evidence kind `{name}`; {}.",
                        cond::registered_sentence(&self.kinds)
                    ))
                })?;
                if want == TURTLE {
                    let mut graph = Graph::new();
                    let k = named(&kind.iri());
                    graph.insert(&oxrdf::Triple::new(
                        k.clone(),
                        named(v::ext::TYPE),
                        named(v::EVIDENCE_KIND_CLASS),
                    ));
                    graph.insert(&oxrdf::Triple::new(
                        k.clone(),
                        named(v::ext::LABEL),
                        oxrdf::Literal::new_simple_literal(kind.label()),
                    ));
                    graph.insert(&oxrdf::Triple::new(
                        k,
                        named(v::IRI_PATTERN),
                        oxrdf::Literal::new_simple_literal(kind.pattern()),
                    ));
                    return Ok(uncached_face(String::new(), Some(graph), TURTLE)?.cacheable());
                }
                Ok(plain(format!(
                    "{}: {}, an evidence IRI matching {}\n",
                    kind.iri(),
                    kind.label(),
                    kind.pattern()
                ))
                .cacheable())
            }
            other => Err(unsupported("ledger-evidence-kind", other)),
        }
    }

    fn name(&self) -> &str {
        "ledger-evidence-kind"
    }

    fn describe(&self) -> Description {
        let names: Vec<String> = self.kinds.iter().map(|k| k.name().to_string()).collect();
        let name_input = || {
            ArgSpec::new("name")
                .summary("The kind's name.")
                .class(v::ext::XSD_STRING)
                .binding()
        };
        Description::new("ledger-evidence-kind")
            .title("An evidence kind")
            .summary(format!(
                "A kind of evidence this host registers: its label in words and the pattern an \
                 evidence IRI of the kind matches. Host configuration, never in a ledger. Only the \
                 form is checked: a CI run's IRI does not say that the run passed. This host \
                 registers: {}.",
                if names.is_empty() {
                    "none".to_string()
                } else {
                    names.join(", ")
                }
            ))
            .verb(Verb::Meta)
            .action(
                ikigai_core::ActionSpec::new(Verb::Source)
                    .summary("The kind's label and pattern.")
                    .requires(CAP_READ)
                    .input(name_input())
                    .input(as_arg(&FACES))
                    .output(PLAIN)
                    .output(TURTLE),
            )
            .action(
                ikigai_core::ActionSpec::new(Verb::Exists)
                    .summary("Whether this host registers a kind by that name.")
                    .requires(CAP_READ)
                    .input(name_input())
                    .output(PLAIN),
            )
    }
}

// ----------------------------------------------------------------- acknowledgment

/// `urn:iki:ledger:{ledger}:acknowledgment`: a principal party's part, or its withdrawal.
#[derive(Clone)]
pub(super) struct AcknowledgmentEndpoint {
    pub(super) kinds: Kinds,
    pub(super) participants: Participants,
    pub(super) tokens: replay::Tokens,
}

#[async_trait]
impl Endpoint for AcknowledgmentEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        if inv.request.verb != Verb::Sink {
            return Err(unsupported("ledger-acknowledgment", inv.request.verb));
        }
        let client = StoreClient::new(inv, ledger_for(inv, Need::Comment)?);
        // ★ One token scope with comment, note and decision, as they share `key=`.
        under_token!(inv, &client, "comment", &self.tokens, |token| self
            .acknowledge(inv, &client, token)
            .await)
    }

    fn name(&self) -> &str {
        "ledger-acknowledgment"
    }

    fn describe(&self) -> Description {
        Description::new("ledger-acknowledgment")
            .title("Acknowledge a requirement of a condition")
            .summary(
                "A principal party's part: a comment of its own kind on the condition's item, \
                 counted for the verified committer only and only when the requirement lists it. \
                 `withdraw=` takes the caller's own acknowledgment back.",
            )
            .verb(Verb::Meta)
            .action(write_scopes(
                replay::declare(
                    ikigai_core::ActionSpec::new(Verb::Sink),
                    self.tokens.window,
                    "the acknowledgment",
                )
                .input(ledger_arg("acknowledgment"))
                .summary(
                    "Acknowledge, or withdraw an acknowledgment. Needs \
                     `urn:cap:ledger:comment:{ledger}` or `urn:cap:ledger:write:{ledger}`, and a \
                     capability that carries a principal the requirement lists.",
                )
                .input(item_arg("The item whose condition this is."))
                .input(
                    ArgSpec::new("when")
                        .summary("`close` or `ready`. With both present, a bare number defaults to close. A requirement IRI or withdrawal identifies its condition.")
                        .class(v::ext::XSD_STRING)
                        .one_of(["close", "ready"])
                        .optional(),
                )
                .input(
                    ArgSpec::new("requirement")
                        .summary("The requirement's number in the condition (`2`) or its IRI.")
                        .class(v::ext::XSD_STRING)
                        .optional(),
                )
                .input(
                    ArgSpec::new("evidence")
                        .summary("Evidence IRIs, separated by spaces: stored as given and never fetched. A party's kinds are the union over its standing acknowledgments.")
                        .class(v::ext::XSD_STRING)
                        .list(ListSeparator::Whitespace)
                        .optional(),
                )
                .input(
                    ArgSpec::new("withdraw")
                        .summary("The IRI of an acknowledgment of yours to take back.")
                        .class(v::ext::XSD_STRING)
                        .optional(),
                )
                .input(
                    ArgSpec::new("content")
                        .summary("A note in words, recorded as the comment's body.")
                        .class(v::ext::XSD_STRING)
                        .optional(),
                )
                .input(
                    ArgSpec::new("key")
                        .summary("A comment key: a second acknowledgment under the same key is answered with the first.")
                        .class(v::ext::XSD_STRING)
                        .optional(),
                )
                .input(epoch_arg("the acknowledgment is written"))
                .input(as_arg(&WRITE_FACES))
                .output(PLAIN)
                .output(JSON),
                CAP_ANY,
            ))
    }
}

impl AcknowledgmentEndpoint {
    async fn acknowledge(
        &self,
        inv: &Invocation<'_>,
        client: &StoreClient<'_, '_>,
        token: Option<&replay::Token>,
    ) -> Result<Representation> {
        let want = wanted_face(inv, &WRITE_FACES)?;
        let key = inv.optional_str("key")?.map(model::parse_key).transpose()?;
        let epoch = parse_epoch(inv)?;
        let withdraw = inv
            .optional_str("withdraw")?
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .map(str::to_string);
        let evidence: Vec<String> = inv
            .optional_str("evidence")?
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_string)
            .collect();
        for one in &evidence {
            sparql::iri(one, "evidence")?;
        }
        let now = now_ms(inv)?;
        // ★ Who made it is the verified committer, and nothing else: a capability without a
        // principal cannot acknowledge, since the record could not say who made it.
        let Some(principal) = inv.capability.principal().map(str::to_string) else {
            return Err(Error::Denied(
                "this capability carries no principal, so an acknowledgment could not say who \
                 made it; nothing was written."
                    .to_string()
                    .into(),
            ));
        };
        let item = require_item(client, inv.inline_str("item")?).await?;
        if let Some(token) = token {
            token.on_item(&item.iri);
        }
        let explicit = inv.optional_str("when")?.is_some();
        let mut when = parse_when(inv)?;
        let mut stored = load_use(client, &item.iri, when).await?;
        if !explicit {
            let asked = if let Some(ack) = &withdraw {
                if stored.is_some() {
                    let ack = sparql::iri(ack, "withdraw")?;
                    client
                        .select(&format!(
                            "SELECT ?req WHERE {{ {} }}",
                            client.in_graph(&format!("{ack} <{}> ?req", v::ACKNOWLEDGES))
                        ))
                        .await?
                        .first()
                        .and_then(|r| r.get("req"))
                        .map(|v| v.value.clone())
                } else {
                    None
                }
            } else {
                inv.optional_str("requirement")?
                    .map(|r| r.trim().to_string())
            };
            let names_other = asked
                .as_ref()
                .is_some_and(|r| r.starts_with(&format!("{}:condition:ready:", item.iri)));
            if stored.is_none() || names_other {
                if let Some(ready) = load_use(client, &item.iri, Use::Ready).await? {
                    when = Use::Ready;
                    stored = Some(ready);
                }
            }
        }
        let use_name = when.word();
        let Some(stored) = stored else {
            return Err(Error::InvalidArgument {
                name: "item".to_string(),
                detail: format!(
                    "{} has no {use_name} condition, so there is nothing to acknowledge; nothing was written.",
                    item.short()
                ),
            });
        };
        let req = match &withdraw {
            Some(ack) => {
                self.withdrawn(client, &item, &stored, ack, &principal)
                    .await?
            }
            None => {
                let asked = inv
                    .optional_str("requirement")?
                    .map(str::trim)
                    .unwrap_or("");
                if asked.is_empty() {
                    return Err(Error::MissingArgument("requirement".to_string()));
                }
                let found = stored.requirements.iter().find(|req| {
                    req.iri == asked || asked.parse::<usize>().ok() == Some(req.number)
                });
                let Some(req) = found else {
                    let numbers: Vec<String> = stored
                        .requirements
                        .iter()
                        .map(|req| req.number.to_string())
                        .collect();
                    return Err(Error::InvalidArgument {
                            name: "requirement".to_string(),
                            detail: format!(
                                "{}'s {use_name} condition has {} {}, not {asked}; nothing was written.",
                                item.short(),
                                if numbers.len() == 1 {
                                    "requirement"
                                } else {
                                    "requirements"
                                },
                                cond::in_words(
                                    &numbers.iter().map(String::as_str).collect::<Vec<_>>()
                                )
                            ),
                        });
                };
                if req.link.is_some() {
                    return Err(Error::InvalidArgument {
                        name: "requirement".to_string(),
                        detail: format!(
                            "{}'s requirement \"{}\" is met by closing each party item done with \
                             its evidence, not by an acknowledgment; nothing was written.",
                            item.short(),
                            req.label
                        ),
                    });
                }
                if !req.principals.contains(&principal) {
                    return Err(Error::Denied(
                        format!(
                            "{}'s requirement \"{}\" lists {} as its {}, not {principal}, so the \
                             acknowledgment was not recorded.",
                            item.short(),
                            req.label,
                            cond::in_words(
                                &req.principals
                                    .iter()
                                    .map(String::as_str)
                                    .collect::<Vec<_>>()
                            ),
                            if req.principals.len() == 1 {
                                "party"
                            } else {
                                "parties"
                            }
                        )
                        .into(),
                    ));
                }
                req.clone()
            }
        };
        check_fence(&item, epoch)?;
        if let Some(key) = &key {
            if let Some(found) = model::find_comment_by_key(client, key).await? {
                return existing_comment(client, want, &found, key).await;
            }
        }
        let who = attribution::resolve(inv, client, self.participants.as_deref(), Dates::None, now)
            .await?;
        let body = inv
            .optional_str("content")?
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| match &withdraw {
                Some(ack) => format!("Withdrew {ack}."),
                None => format!("Acknowledged \"{}\".", req.label),
            });
        let comment = client.ledger().comment(&mint_id(client.ledger(), now)?);
        let mut extra = String::new();
        match &withdraw {
            Some(ack) => extra.push_str(&format!("\n<{comment}> <{}> <{ack}> .", v::WITHDRAWS)),
            None => {
                extra.push_str(&format!(
                    "\n<{comment}> <{}> <{}> ; <{}> <{}> .",
                    v::ext::TYPE,
                    v::ACKNOWLEDGMENT_CLASS,
                    v::ACKNOWLEDGES,
                    req.iri
                ));
                for one in &evidence {
                    extra.push_str(&format!(
                        "\n<{comment}> <{}> {} .",
                        v::EVIDENCE,
                        sparql::iri(one, "evidence")?
                    ));
                }
            }
        }
        // ★ Only while the requirement still stands: a declaration made again between the read
        // and this write mints new requirement IRIs, and the acknowledgment is refused whole.
        let guard = format!(
            "{} <{}> <{}> <{}> .",
            fence_clause(&item.iri, epoch),
            stored.iri,
            v::REQUIRES,
            req.iri
        );
        let guard = if when == Use::Ready {
            format!(
                "{guard} <{}> <{}> <{}> .",
                item.iri,
                when.predicate(),
                stored.iri
            )
        } else {
            guard
        };
        let answer = |missing: &[Missing], too_many: Option<&TooMany>| -> Result<Representation> {
            let mine: Vec<&Missing> = missing
                .iter()
                .filter(|row| {
                    row.requirement == req.iri && row.party.as_deref() == Some(&principal)
                })
                .collect();
            let state = if let Some(too_many) = too_many {
                format!("its {use_name} condition {}", too_many.words())
            } else if mine.iter().any(|row| row.why == "not acknowledged") {
                "this party has not acknowledged".to_string()
            } else {
                let kinds: Vec<String> = mine.iter().filter_map(|row| row.kind.clone()).collect();
                if kinds.is_empty() {
                    "nothing more is needed from this party".to_string()
                } else {
                    format!("still missing {}", kinds_words(&kinds, &self.kinds))
                }
            };
            if want == JSON {
                let ledger = client.ledger();
                let mut answer = json::answer(
                    ledger,
                    if withdraw.is_some() {
                        "withdrew"
                    } else {
                        "acknowledged"
                    },
                    json::item_ref(ledger, item.number, &item.iri),
                );
                answer.comment = Some(json::comment(&written(
                    &comment, &item.iri, &body, &who, now,
                )));
                answer.key = key.clone();
                answer.evidence = evidence.clone();
                return Ok(json_repr(json::render(&answer)?));
            }
            Ok(plain(match &withdraw {
                Some(ack) => format!(
                    "withdrew {ack} on {} for \"{}\" as {principal}: {state}\n",
                    item.short(),
                    req.label
                ),
                None => format!(
                    "acknowledged {} for \"{}\" as {principal}: {state}\n",
                    item.short(),
                    req.label
                ),
            }))
        };
        // ★ Read before the write, so a condition too large to check is refused with nothing
        // written (ledger #4825, the second review of PR 175).
        let before = missing_for(client, &item.iri, &self.kinds, when)
            .await?
            .map_err(|too_many| too_many.acknowledgment(&item.short()))?;
        let record = match token {
            Some(token) => {
                // The answer the write will give, predicted from the rows with this one in.
                let mut rows = before;
                predict(
                    &mut rows,
                    &req,
                    &principal,
                    withdraw.is_some(),
                    &evidence,
                    &self.kinds,
                );
                Some(token.triples(&answer(&rows, None)?, now))
            }
            None => None,
        };
        let triples = match &record {
            Some(record) => format!("{record}{extra}"),
            None => extra.clone(),
        };
        let comment = write_keyed_comment(
            client,
            &item.iri,
            &body,
            &who,
            now,
            key.as_deref(),
            Handback::Unchanged,
            &guard,
            &CommentExtra {
                decision: None,
                checkpoint: None,
                note: None,
                acks: &[],
                acks_epoch: 0,
                acker: note::Acker::of(inv),
                iri: Some(&comment),
                replay: Some(&triples),
                answers: None,
                own: None,
                rejects_by: None,
            },
        )
        .await?;
        if !comment_written(client, &comment).await? {
            if let Some(key) = &key {
                if let Some(found) = model::find_comment_by_key(client, key).await? {
                    return existing_comment(client, want, &found, key).await;
                }
            }
            if let Some(epoch) = epoch {
                let now = model::load_item(client, &item.iri).await?.unwrap_or(item);
                return Err(fence_refusal(&now, epoch));
            }
            return Err(Error::Conflict(format!(
                "{}'s {use_name} condition was declared again while this acknowledgment was in \
                 flight, so it was not recorded; read {} and acknowledge the requirement it \
                 has now.",
                item.short(),
                resource_iri(client.ledger(), &item)
            )));
        }
        // A party linked between the read and the write can make the check too large now: the
        // acknowledgment stands, and its answer says the condition cannot be checked.
        match missing_for(client, &item.iri, &self.kinds, when).await? {
            Ok(rows) => answer(&rows, None),
            Err(too_many) => answer(&[], Some(&too_many)),
        }
    }

    /// The requirement an acknowledgment named, once `ack` is checked as the caller's own.
    async fn withdrawn(
        &self,
        client: &StoreClient<'_, '_>,
        item: &Item,
        stored: &Stored,
        ack: &str,
        principal: &str,
    ) -> Result<StoredRequirement> {
        let iri = sparql::iri(ack, "withdraw")?;
        let rows = client
            .select(&format!(
                "SELECT ?req ?who WHERE {{ {} }}",
                client.in_graph(&format!(
                    "{iri} <{}> <{}> ; <{}> <{}> ; <{}> ?req . OPTIONAL {{ {iri} <{}> ?who }}",
                    v::ext::TYPE,
                    v::ACKNOWLEDGMENT_CLASS,
                    v::ON_ITEM,
                    item.iri,
                    v::ACKNOWLEDGES,
                    v::COMMITTER
                ))
            ))
            .await?;
        let Some(row) = rows.first() else {
            return Err(Error::InvalidArgument {
                name: "withdraw".to_string(),
                detail: format!(
                    "{ack} is not an acknowledgment on {}; nothing was written.",
                    item.short()
                ),
            });
        };
        let maker = row.get("who").map(|b| b.value.clone()).unwrap_or_default();
        if maker != principal {
            return Err(Error::Denied(
                format!(
                    "{ack} was made by {}, and only its maker may withdraw it; nothing was \
                     written.",
                    if maker.is_empty() {
                        "nobody recorded"
                    } else {
                        &maker
                    }
                )
                .into(),
            ));
        }
        let req = row.get("req").map(|b| b.value.clone()).unwrap_or_default();
        stored
            .requirements
            .iter()
            .find(|r| r.iri == req)
            .cloned()
            .ok_or_else(|| Error::InvalidArgument {
                name: "withdraw".to_string(),
                detail: format!(
                    "{ack} acknowledges a requirement of a declaration since replaced, so it \
                     already counts for nothing; nothing was written."
                ),
            })
    }
}

/// The missing rows as they will be once this acknowledgment (or withdrawal) lands, for the
/// answer a request token records before the write.
fn predict(
    rows: &mut Vec<Missing>,
    req: &StoredRequirement,
    principal: &str,
    withdraw: bool,
    evidence: &[String],
    kinds: &[EvidenceKind],
) {
    let mine =
        |row: &Missing| row.requirement == req.iri && row.party.as_deref() == Some(principal);
    if withdraw {
        // A withdrawal leaves what the others stand for; a fresh read after the write is the
        // authority, and a token replays only the shape of this answer.
        return;
    }
    rows.retain(|row| !(mine(row) && row.why == "not acknowledged"));
    let already: Vec<String> = rows
        .iter()
        .filter(|row| mine(row))
        .filter_map(|row| row.kind.clone())
        .collect();
    let had_any = !rows.iter().any(&mine);
    rows.retain(|row| {
        !(mine(row)
            && row.kind.as_ref().is_some_and(|kind| {
                kinds
                    .iter()
                    .find(|k| &k.iri() == kind)
                    .is_some_and(|k| evidence.iter().any(|e| k.matches(e)))
            }))
    });
    if had_any && already.is_empty() {
        for kind in &req.kinds {
            let shown = kinds
                .iter()
                .find(|k| &k.iri() == kind)
                .is_some_and(|k| evidence.iter().any(|e| k.matches(e)));
            if !shown {
                rows.push(Missing {
                    requirement: req.iri.clone(),
                    party: Some(principal.to_string()),
                    why: "evidence missing".to_string(),
                    kind: Some(kind.clone()),
                    principal: true,
                    withdrawn: false,
                    class: Class::default(),
                });
            }
        }
    }
}

// --------------------------------------------------------------------- the close

/// What a close must do about its item's condition.
pub(super) enum Gate {
    /// No condition governs this close.
    Free,
    /// The condition held when read; the update checks it again, once, in its first operation,
    /// and every later operation requires that operation's transient marker.
    Checked,
    /// The closer overrode an unmet, overridable condition.
    Override {
        condition: String,
        reason: String,
        missing: Vec<String>,
        said: String,
    },
}

impl Gate {
    /// Whether the update carries the condition.
    pub(super) fn checked(&self) -> bool {
        matches!(self, Gate::Checked)
    }

    /// The check the close's first operation carries, from lists read now: the missing query's
    /// body as a `FILTER`, which holds when the item is already closed or nothing is missing.
    /// Empty when nothing is checked. Read again on every attempt, so a close made again after
    /// a write in flight checks fresh lists. With it, how many items the lists link, for
    /// [`TooMany`] when the whole update passes the host's bound.
    pub(super) async fn check(
        &self,
        client: &StoreClient<'_, '_>,
        item: &str,
        kinds: &[EvidenceKind],
    ) -> Result<(String, usize)> {
        if !self.checked() {
            return Ok((String::new(), 0));
        }
        let lists = lists(client, item).await?;
        Ok((
            format!(
                "FILTER(EXISTS {{ <{item}> <{}> <{}> }} || NOT EXISTS {{ {} }})",
                v::STATUS,
                v::CLOSED,
                cond::missing_pattern(item, kinds, &lists)?
            ),
            lists.linked(),
        ))
    }

    /// The pattern every operation of the close carries: the marker the first operation wrote
    /// when the condition held (or the item was already closed). Empty when nothing is checked.
    pub(super) fn guard(&self, item: &str, marker: &str) -> String {
        match self {
            Gate::Checked => format!("<{item}> <{}> <{marker}> .", v::CONDITION_HELD),
            _ => String::new(),
        }
    }

    /// ★ **The check, once, first** (ledger #4825): the missing query is far too large to repeat
    /// in each of the close's twenty operations (the store refuses an update past its algebra
    /// bound), so the first operation evaluates it and writes a transient marker only when it
    /// holds, every later operation requires the marker, and the last removes it. One update is
    /// one transaction under the store's write lock, so no reader ever sees the marker.
    pub(super) fn open_op(
        &self,
        client: &StoreClient<'_, '_>,
        item: &str,
        marker: &str,
        check: &str,
    ) -> String {
        if !self.checked() {
            return String::new();
        }
        format!(
            "INSERT {{ {} }} WHERE {{ {} }}",
            client.in_graph(&format!("<{item}> <{}> <{marker}> .", v::CONDITION_HELD)),
            client.in_graph(&format!("{} {check}", live(item)))
        )
    }

    /// The last operation: the marker goes.
    pub(super) fn close_op(
        &self,
        client: &StoreClient<'_, '_>,
        item: &str,
        marker: &str,
    ) -> String {
        if !self.checked() {
            return String::new();
        }
        let triple = format!("<{item}> <{}> <{marker}>", v::CONDITION_HELD);
        format!(
            "DELETE {{ {} }} WHERE {{ {} }}",
            client.in_graph(&triple),
            client.in_graph(&triple)
        )
    }

    /// The override's three facts, on the close's status event, once it is written.
    pub(super) fn override_op(&self, client: &StoreClient<'_, '_>, event: &str) -> String {
        let Gate::Override {
            condition,
            reason,
            missing,
            ..
        } = self
        else {
            return String::new();
        };
        let mut triples = format!(
            "<{event}> <{}> <{condition}> ; <{}> {} .",
            v::OVERRODE_CONDITION,
            v::OVERRIDE_REASON,
            literal(reason)
        );
        for party in missing {
            triples.push_str(&format!(" <{event}> <{}> <{party}> .", v::OVERRODE_MISSING));
        }
        format!(
            "INSERT {{ {} }} WHERE {{ {} }}",
            client.in_graph(&triples),
            client.in_graph(&format!(
                "<{event}> <{}> <{}> .",
                v::ext::TYPE,
                v::STATUS_EVENT_CLASS
            ))
        )
    }

    /// The override's three facts as triples, for the write shapes.
    pub(super) fn override_triples(&self, event: &oxrdf::NamedNode) -> Vec<oxrdf::Triple> {
        let Gate::Override {
            condition,
            reason,
            missing,
            ..
        } = self
        else {
            return Vec::new();
        };
        let mut out = vec![
            oxrdf::Triple::new(
                event.clone(),
                named(v::OVERRODE_CONDITION),
                named(condition),
            ),
            oxrdf::Triple::new(
                event.clone(),
                named(v::OVERRIDE_REASON),
                oxrdf::Literal::new_simple_literal(reason),
            ),
        ];
        for party in missing {
            out.push(oxrdf::Triple::new(
                event.clone(),
                named(v::OVERRODE_MISSING),
                named(party),
            ));
        }
        out
    }
}

/// The refusal of a close whose condition is not met, from `report`.
pub(super) fn refusal(
    ledger: &Ledger,
    item: &Item,
    report: &Report,
    kinds: &[EvidenceKind],
) -> Error {
    let short = item.short();
    let missing = missing_sentences(report, kinds);
    if report.stored.overridable {
        Error::Conflict(format!(
            "{short} was not closed: its close condition is not met. {missing} Nothing was \
             written. Read {} for what is missing, or send the close again with override= and \
             the reason.",
            resource_iri(ledger, item)
        ))
    } else {
        Error::Conflict(format!(
            "{short} was not closed: its close condition is not met, and it does not allow an \
             override. {missing} Nothing was written. Wait for the missing parts, or remove the \
             condition under the write grant."
        ))
    }
}

/// Decide what a close of `item` with reason `reason` must do about its condition, before
/// anything is written. Only `done` on an open item is governed.
pub(super) async fn gate(
    client: &StoreClient<'_, '_>,
    item: &Item,
    reason: &str,
    override_reason: Option<&str>,
    kinds: &Checking,
) -> Result<Gate> {
    let short = item.short();
    if let Some(given) = override_reason {
        if given.trim().is_empty() {
            return Err(Error::InvalidArgument {
                name: "override".to_string(),
                detail: "override= needs a reason in words, which the close records; nothing \
                         was written."
                    .to_string(),
            });
        }
    }
    let report = if reason == "done" && item.open {
        report(client, &item.iri, kinds).await?
    } else {
        None
    };
    if let Some(too_many) = report.as_ref().and_then(|r| r.too_many.as_ref()) {
        return Err(too_many.close(&short));
    }
    let Some(report) = report else {
        if override_reason.is_some() {
            return Err(Error::InvalidArgument {
                name: "override".to_string(),
                detail: format!(
                    "{short}'s close is not checked against a close condition (it has none, it \
                     is already closed, or the reason is not done), so there is nothing to \
                     override; send the close without override=. Nothing was written."
                ),
            });
        }
        return Ok(Gate::Free);
    };
    match (report.met(), override_reason) {
        (true, None) => Ok(Gate::Checked),
        (true, Some(_)) => Err(Error::InvalidArgument {
            name: "override".to_string(),
            detail: format!(
                "{short}'s close condition is met, so there is nothing to override; send the \
                 close without override=. Nothing was written."
            ),
        }),
        (false, None) => Err(refusal(client.ledger(), item, &report, kinds)),
        (false, Some(_)) if !report.stored.overridable => {
            Err(refusal(client.ledger(), item, &report, kinds))
        }
        (false, Some(reason)) => {
            let missing = report.missing_parties();
            let n = missing.len();
            let said = format!(
                ", overriding its close condition: {} ({}). Reason: {}",
                match n {
                    0 => "a requirement had too few parties".to_string(),
                    1 => "1 party had not done its part".to_string(),
                    n => format!("{n} parties had not done their part"),
                },
                missing_sentences(&report, kinds).trim_end_matches('.'),
                reason.trim()
            );
            Ok(Gate::Override {
                condition: report.stored.iri.clone(),
                reason: reason.trim().to_string(),
                missing,
                said,
            })
        }
    }
}

/// ★ **The copy bound** (ledger #4825, the first review of PR 175). The close's check copies its
/// item, its condition and its parties into the store's private copy, so a condition with very
/// many parties can still pass the host's bound. The store refuses that as `InvalidArgument` on
/// `content`, an argument the close does not have: this turns it into the ledger's own sentence,
/// naming the bound the store's refusal names. Any other error passes through.
pub(super) fn over_the_bound(item: &Item, error: Error) -> Error {
    let Error::InvalidArgument { name, detail } = &error else {
        return error;
    };
    if name != "content" {
        return error;
    }
    let Some(bound) = regex::Regex::new(r"copies at most ([0-9]+) quads")
        .expect("a constant pattern")
        .captures(detail)
        .and_then(|found| found.get(1))
        .map(|bound| bound.as_str().to_string())
    else {
        return error;
    };
    Error::Conflict(copy_bound_refusal(&item.short(), &bound))
}

/// The sentence of [`over_the_bound`].
pub(super) fn copy_bound_refusal(short: &str, bound: &str) -> String {
    format!(
        "{short} was not closed: checking its close condition inside the close needs more than \
         this host's bound of {bound} quads, because its parties and their records hold more \
         than that. Nothing was written. Ask the host to raise that bound, or remove the \
         condition under the write grant and check its parties by hand."
    )
}

/// After a guarded close wrote nothing and the item is still open: the refusal, from a fresh
/// read, or `None` when the condition holds now and the close should be made again.
pub(super) async fn refusal_now(
    client: &StoreClient<'_, '_>,
    item: &Item,
    kinds: &Checking,
) -> Result<Option<Error>> {
    Ok(match report(client, &item.iri, kinds).await? {
        Some(Report {
            too_many: Some(too_many),
            ..
        }) => Some(too_many.close(&item.short())),
        Some(report) if !report.met() => Some(refusal(client.ledger(), item, &report, kinds)),
        _ => None,
    })
}

// ---------------------------------------------------------------------- the doctor

pub(super) struct StuckItem<'a> {
    number: i64,
    iri: String,
    first: Missing,
    binding: &'a crate::sparql::Row,
}

impl StuckItem<'_> {
    fn reason(&self, ledger: &Ledger, kinds: &[EvidenceKind]) -> String {
        let who = self
            .binding
            .get("partyNumber")
            .and_then(|b| b.as_i64())
            .map(|number| ledger.number(number))
            .or_else(|| self.first.party.clone())
            .unwrap_or_default();
        let requirement = self
            .binding
            .get("requirementLabel")
            .map_or(self.first.requirement.as_str(), |b| &b.value);
        match self.first.why.as_str() {
            "too few parties" => format!("Requirement \"{requirement}\" has too few parties."),
            "closed, not done" => format!("{who} is closed, but not done."),
            "evidence missing" => {
                let kind = kind_words(self.first.kind.as_deref().unwrap_or_default(), kinds);
                if self.first.principal {
                    format!("{who} acknowledged without {kind}.")
                } else {
                    format!("{who} is closed done without {kind}.")
                }
            }
            "not acknowledged" => {
                format!("{who} withdrew its acknowledgment and has not acknowledged again.")
            }
            "in another ledger" => {
                format!("{who} is in another ledger, and its close evidence is not readable here.")
            }
            crate::condition::OLDER_MIRROR => format!(
                "{}.",
                crate::condition::older_mirror_words(
                    &who,
                    self.first
                        .party
                        .as_deref()
                        .and_then(Ledger::of_subject)
                        .as_ref()
                        .map(|l| l.name())
                )
            ),
            _ => unreachable!("a stuck item has only gaps that need a person"),
        }
    }
}

/// The inventory and doctor consume the same rows, and run the same classifier as the
/// one-item resource. Sort by item number and prefer a named party to a shortage.
pub(super) fn stuck_open<'a>(
    bindings: &'a [crate::sparql::Row],
    kinds: &[EvidenceKind],
) -> Vec<StuckItem<'a>> {
    let mut items: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for row in bindings {
        if let (Some(item), Some(number), Some(gap)) = (
            row.get("item"),
            row.get("number").and_then(|b| b.as_i64()),
            Missing::from_row(row),
        ) {
            items
                .entry((number, item.value.clone()))
                .or_default()
                .push((gap, row));
        }
    }
    items
        .into_iter()
        .filter_map(|((number, iri), mut gaps)| {
            gaps.sort_by(|(a, _), (b, _)| a.party.is_none().cmp(&b.party.is_none()).then(a.cmp(b)));
            let (mut missing, bindings): (Vec<_>, Vec<_>) = gaps.into_iter().unzip();
            classify(&mut missing, kinds);
            (State::of(&missing) == State::Stuck).then(|| StuckItem {
                number,
                iri,
                first: missing.remove(0),
                binding: bindings[0],
            })
        })
        .collect()
}

/// The doctor's condition checks, in the order they report.
pub(super) const CHECKS: [&str; 4] = [
    "condition-closed-unmet",
    "condition-unknown-kind",
    "condition-empty",
    "condition-stuck",
];

/// Whether the ledger holds any close condition: the doctor runs its condition checks, and
/// names them, only then, so a ledger without one reads exactly as before.
pub(super) async fn any(client: &StoreClient<'_, '_>) -> Result<bool> {
    client
        .ask(&format!(
            "ASK {{ {} }}",
            client.in_graph(&format!(
                "?item (<{}>|<{}>) ?c",
                v::CLOSE_WHEN,
                v::READY_WHEN
            ))
        ))
        .await
}

/// The doctor's condition problems.
pub(super) async fn problems(
    client: &StoreClient<'_, '_>,
    kinds: &Checking,
) -> Result<Vec<json::Problem>> {
    let ledger = client.ledger().clone();
    let mut out = Vec::new();
    let fill = |query: &str| {
        let registered: Vec<String> = kinds.iter().map(|k| format!("<{}>", k.iri())).collect();
        // No registered kinds means every kind is unknown. Avoid a zero-operand NOT IN.
        let unknown = if registered.is_empty() {
            "true".to_string()
        } else {
            format!("?kind NOT IN ({})", registered.join(", "))
        };
        query
            .replace("$GRAPH", &format!("<{}>", ledger.graph()))
            .replace("$UNKNOWN", &unknown)
    };
    let problem =
        |check: &str, number: i64, iri: &str, detail: String, remedy: String| json::Problem {
            check: check.to_string(),
            item: json::item_ref(&ledger, number, iri),
            detail,
            remedy,
            holder: None,
            states: Vec::new(),
            expires: None,
        };
    // condition-closed-unmet: closed done, no override recorded, and the condition misses.
    let rows = client
        .select(&fill(include_str!("../doctor/condition_closed_unmet.rq")))
        .await?;
    for row in &rows {
        let (Some(iri), Some(number)) = (
            row.get("item").map(|b| b.value.clone()),
            row.get("number").and_then(|b| b.as_i64()),
        ) else {
            continue;
        };
        let Some(item) = model::load_item(client, &iri).await? else {
            continue;
        };
        let Some(report) = report(client, &iri, kinds).await? else {
            continue;
        };
        if report.met() {
            continue;
        }
        let short = ledger.number(number);
        let what = match &report.too_many {
            // Closed while it cannot be checked (by an older writer): never counted met.
            Some(too_many) => format!("its close condition {}.", too_many.words()),
            None => missing_sentences(&report, kinds),
        };
        out.push(problem(
            CHECKS[0],
            number,
            &iri,
            format!("{short} closed with its condition unmet: {what}"),
            format!(
                "a writer older than {} is the likely cause: upgrade every host that writes this \
                 ledger, then reopen {short} (`sink {} item={number}`) or record what is missing; \
                 see {}",
                FIRST_CHECKING_RELEASE,
                ledger.resource("reopen"),
                resource_iri(&ledger, &item)
            ),
        ));
    }
    let rows = client
        .select(&fill(include_str!("../doctor/condition_unknown_kind.rq")))
        .await?;
    for row in &rows {
        let (Some(iri), Some(number), Some(kind)) = (
            row.get("item").map(|b| b.value.clone()),
            row.get("number").and_then(|b| b.as_i64()),
            row.get("kind").map(|b| b.value.clone()),
        ) else {
            continue;
        };
        let short = ledger.number(number);
        let use_name = row.get("use").map_or("close", |b| b.value.as_str());
        let when_arg = if use_name == "ready" {
            " when=ready"
        } else {
            ""
        };
        out.push(problem(
            CHECKS[1],
            number,
            &iri,
            format!(
                "{short}'s {use_name} condition names the evidence kind {kind}, which this host does \
                 not register, so it cannot be met as things stand"
            ),
            format!(
                "register the kind on every host that writes this ledger, or declare the \
                 condition again without it (`sink {}{when_arg} content=<Turtle>`); {}",
                ledger.resource(&format!("item:{number}:condition")),
                cond::registered_sentence(kinds)
            ),
        ));
    }
    let rows = client
        .select(&fill(include_str!("../doctor/condition_empty.rq")))
        .await?;
    for row in &rows {
        let (Some(iri), Some(number), Some(label)) = (
            row.get("item").map(|b| b.value.clone()),
            row.get("number").and_then(|b| b.as_i64()),
            row.get("label").map(|b| b.value.clone()),
        ) else {
            continue;
        };
        let short = ledger.number(number);
        let use_name = row.get("use").map_or("close", |b| b.value.as_str());
        out.push(problem(
            CHECKS[2],
            number,
            &iri,
            format!(
                "{short}'s {use_name} requirement \"{label}\" has no parties, so it does not hold"
            ),
            format!(
                "link the party items to {short} (`sink {} item=<party> content={short} \
                 type=<link>`), or declare the condition again",
                ledger.resource("link")
            ),
        ));
    }
    let rows = client
        .select(&format!(
            "{}SELECT DISTINCT {} ?partyNumber ?requirementLabel WHERE {{ {} }}",
            cond::PREFIXES,
            cond::OPEN_MISSING_COLUMNS,
            cond::open_missing_pattern(&ledger.graph(), kinds, true)?,
        ))
        .await?;
    for stuck in stuck_open(&rows, kinds) {
        let short = ledger.number(stuck.number);
        out.push(problem(
            CHECKS[3],
            stuck.number,
            &stuck.iri,
            format!(
                "{short}'s close condition cannot be met as things stand. {}",
                stuck.reason(&ledger, kinds)
            ),
            "reopen or fix the named party, or add a party if more are needed. Remove the \
             condition or declare it again, or, if it allows an override, close with an \
             override and give its reason."
                .into(),
        ));
    }
    Ok(out)
}

#[cfg(test)]
#[test]
fn a_stale_list_is_waiting_and_does_not_claim_the_requirements_are_met() {
    let mut rows = vec![Missing {
        requirement: String::new(),
        party: Some("urn:party:new".into()),
        why: CHANGED.into(),
        kind: None,
        principal: false,
        withdrawn: false,
        class: Class::default(),
    }];
    classify(&mut rows, &[]);
    let report = Report {
        stored: Stored {
            iri: "urn:condition:test".into(),
            overridable: true,
            requirements: vec![StoredRequirement::default()],
        },
        too_many: None,
        rows,
        parties: BTreeMap::new(),
    };
    assert_eq!(report.state(), State::Waiting);
    assert_eq!(
        plain_face("#1", Some(&report), None, &[]),
        "#1: close condition is waiting while its records change. Read it again. No ready condition.\n"
    );
}

/// ★ **Each write enforces its own grant, past the kernel** (ledger #4825, the second review of
/// PR 175). The kernel pre-checks the capability an action DECLARES, so a test through the
/// kernel cannot tell a declare or remove that enforces `comment:` from one that enforces
/// `write:`: the declared `write:` refuses a comment grant first. These call the endpoints
/// directly, as the kernel would after its pre-check, under the grant one step short of the
/// one each enforces: a weaker check inside lets the call reach the store (which a detached
/// invocation cannot issue to) and fails with another error, not this denial.
/// A first claim refused by its ready condition.
pub(super) fn ready_claim_refusal(
    client: &StoreClient<'_, '_>,
    item: &Item,
    report: &Report,
    kinds: &[EvidenceKind],
) -> Error {
    let missing = if let Some(too_many) = &report.too_many {
        too_many.words()
    } else {
        missing_sentences(report, kinds)
    };
    Error::Conflict(format!("{} was not claimed: its ready condition is not met. {missing} Nothing was written. Read {} for what is missing, wait for the condition, or claim with early=true.", item.short(), resource_iri(client.ledger(), item)))
}

#[cfg(test)]
mod enforced_past_the_kernel {
    use super::*;
    use ikigai_core::{ArgRef, Bindings, Capability, Iri, Request};

    fn invoke(
        endpoint: &dyn Endpoint,
        verb: Verb,
        iri: &str,
        bindings: &Bindings,
        scopes: &[&str],
    ) -> Result<Representation> {
        let capability = Capability::scoped(
            scopes
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<String>>(),
        )
        .with_principal("urn:iki:host:gonk:client:owner")
        .expect("a principal");
        let request = Request::new(verb, Iri::parse(iri).expect("an IRI"))
            .with_arg("content", ArgRef::Inline(b"irrelevant".to_vec()))
            .with_arg("item", ArgRef::Inline(b"#1".to_vec()))
            .with_arg("requirement", ArgRef::Inline(b"1".to_vec()));
        let inv = Invocation::detached(&request, bindings, &capability);
        futures::executor::block_on(endpoint.invoke(&inv))
    }

    fn denied(result: Result<Representation>, scope: &str, broader: &str) {
        match result {
            Err(Error::Denied(denial)) => assert_eq!(
                denial.to_string(),
                format!(
                    "this capability holds neither `{scope}` nor `{broader}`, and this resource \
                     takes either. A ledger grant names exactly one ledger, and a grant for \
                     another verb (a worker's claim and comment, say) does not reach this one"
                )
            ),
            Err(other) => panic!("not the endpoint's own denial: {other:?}"),
            Ok(_) => panic!("allowed"),
        }
    }

    #[test]
    fn declare_and_remove_enforce_write_not_comment() {
        let endpoint = ConditionEndpoint {
            kinds: Arc::new(Checking {
                kinds: Vec::new(),
                query_bytes: cond::DEFAULT_QUERY_BYTES,
            }),
            participants: None,
        };
        let mut bindings = Bindings::new();
        bindings.insert("ledger", "default");
        bindings.insert("id", "1");
        let comment = [
            "urn:cap:ledger:read:default",
            "urn:cap:ledger:comment:default",
            "urn:cap:ledger:close:default",
        ];
        for verb in [Verb::Sink, Verb::Delete] {
            let result = invoke(
                &endpoint,
                verb,
                "urn:iki:ledger:default:item:1:condition",
                &bindings,
                &comment,
            );
            match result {
                Err(Error::Denied(denial)) => assert_eq!(
                    denial.to_string(),
                    "this capability does not hold `urn:cap:ledger:write:default`. A ledger \
                     grant names exactly one ledger — holding a grant over another ledger \
                     satisfies the declared family `urn:cap:ledger:write:*` but not this \
                     resource, which is the point of naming them",
                    "{verb:?}"
                ),
                Err(other) => panic!("{verb:?}: not the endpoint's own denial: {other:?}"),
                Ok(_) => panic!("{verb:?}: allowed under comment:"),
            }
        }
    }

    #[test]
    fn an_acknowledgment_enforces_comment_not_read() {
        let endpoint = AcknowledgmentEndpoint {
            kinds: Arc::new(Checking {
                kinds: Vec::new(),
                query_bytes: cond::DEFAULT_QUERY_BYTES,
            }),
            participants: None,
            tokens: replay::Tokens::new(replay::DEFAULT_WINDOW),
        };
        let mut bindings = Bindings::new();
        bindings.insert("ledger", "default");
        denied(
            invoke(
                &endpoint,
                Verb::Sink,
                "urn:iki:ledger:default:acknowledgment",
                &bindings,
                &[
                    "urn:cap:ledger:read:default",
                    "urn:cap:ledger:close:default",
                ],
            ),
            "urn:cap:ledger:comment:default",
            "urn:cap:ledger:write:default",
        );
    }
}
