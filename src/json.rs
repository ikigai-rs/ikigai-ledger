//! **The JSON face**: `as=application/json` on `ledgers`, `items`, `count`, `item:{id}` and `next`, and
//! on the answers of `append`, `comment`, `close` and `link`.
//!
//! # ★ Why this exists
//!
//! The plain face is for a human at a REPL, and machines were parsing it: gonk's `roborev`
//! and `kata` bridges read `iri:` lines, status tokens, `blocks:` lines and the `#N <iri>`
//! answer out of it, so any change to how a line is laid out broke them silently. This face
//! is the contract they parse instead, and the plain face stays exactly as it was.
//!
//! # The shape, and how it is versioned
//!
//! Every document is an object carrying `"schema": 1` and, except for the inventory,
//! `"ledger"`, then its payload. The number is [`SCHEMA`]. **Adding a field does not change it** (a reader ignores what it does
//! not know, and these types deserialize that way); **renaming, removing or retyping a field
//! does**. Field order is fixed (the order below), absent values are `null` rather than
//! missing — except the per-outcome fields of an [`Answer`], listed there — and times are
//! `xsd:dateTime` lexical forms in UTC (`2026-09-15T00:00:00.000Z`), the same strings the
//! Turtle face carries.
//!
//! One item, as `item:{id}` serves it (formatted here; the face is one compact line):
//!
//! ```
//! use ikigai_ledger::json::{ItemDocument, SCHEMA};
//! let served = r##"{
//!   "schema": 1,
//!   "ledger": "default",
//!   "item": {
//!     "number": 12, "display": "#12",
//!     "iri": "urn:iki:ledger:default:item:01m491qbh6e51p14abcdefg",
//!     "kind": null,
//!     "title": "Fix the thing", "body": "It is broken.",
//!     "status": "open", "closed_reason": null,
//!     "priority": 1, "deferred": false,
//!     "labels": ["rust"],
//!     "about": ["urn:repo:file:x/src/a.rs"],
//!     "key": "urn:roborev:finding:0123",
//!     "author": "brian", "revision": null,
//!     "claim": {"holder": "satellite", "purpose": "brief-x"},
//!     "created": "2026-09-15T00:00:00.000Z", "modified": "2026-09-15T00:00:00.000Z",
//!     "links": [{"type": "blocks", "target": {"number": 13, "display": "#13",
//!                "iri": "urn:iki:ledger:default:item:01m491qbh6e51p14abcdefh"}}],
//!     "comments": [{"id": "urn:iki:ledger:default:comment:01m491qbh6e51p14abcdefj",
//!                   "author": "chris", "time": "2026-09-15T00:00:00.000Z",
//!                   "text": "looked at it"}],
//!     "closed_at": null
//!   }
//! }"##;
//! let doc: ItemDocument = serde_json::from_str(served).unwrap();
//! assert_eq!(doc.schema, SCHEMA);
//! assert_eq!(doc.item.number, 12);
//! assert_eq!(doc.item.key.as_deref(), Some("urn:roborev:finding:0123"));
//! assert_eq!(doc.item.links[0].kind, "blocks");
//! assert_eq!(doc.item.links[0].target.number, Some(13));
//! assert_eq!(doc.item.claim.as_ref().unwrap().holder, "satellite");
//! // Open, so no close date; `closed_at_source` is absent unless the date was imported.
//! assert_eq!(doc.item.closed_at, None);
//! assert_eq!(doc.item.closed_at_source, None);
//! // A field this version does not know is ignored, which is what makes adding one safe.
//! let newer = served.replacen("\"schema\": 1,", "\"schema\": 1, \"later\": true,", 1);
//! assert!(serde_json::from_str::<ItemDocument>(&newer).is_ok());
//! ```
//!
//! ## A row that leaves parts out: `omitted`
//!
//! `items` and `next` take `omit=` (a comma-separated subset of `body`, `comments`,
//! `attribution`) and `comments=` (`all`, the default; `last`; `none`), so a face that draws a
//! list need not carry text it does not show (ledger #3781). The row stays schema 1, so nothing
//! changes type: an omitted `body` is `""`, omitted `comments` are `[]` (or the one latest
//! comment under `comments=last`), and an omitted `attribution` is absent, which reads as
//! `null`, on the item and its comments. Every item carries [`Item::omitted`], last: the sorted
//! list of what THAT row left out, `[]` when nothing was. It is how a reader tells "left out"
//! from "empty".
//!
//! ```
//! use ikigai_ledger::json::ItemsDocument;
//! // `items omit=body,attribution comments=last as=application/json`, one row.
//! let served = r##"{"schema": 1, "ledger": "default", "count": 1, "total": 1, "offset": 0,
//!   "items": [{
//!     "number": 1, "display": "#1",
//!     "iri": "urn:iki:ledger:default:item:01m491qbh6e51p14abcdefg",
//!     "kind": null, "title": "Fix the thing", "body": "",
//!     "status": "open", "closed_reason": null, "priority": null, "deferred": false,
//!     "labels": [], "about": [], "key": null, "author": "brian", "revision": null,
//!     "claim": null,
//!     "created": "2026-09-15T00:00:00.000Z", "modified": "2026-09-15T00:00:00.000Z",
//!     "links": [], "children": [],
//!     "comments": [{"id": "urn:iki:ledger:default:comment:01m491qbh6e51p14abcdefk",
//!                   "author": "chris", "time": "2026-09-15T00:00:01.000Z",
//!                   "text": "the latest", "kind": "comment"}],
//!     "defects": [], "state": "filed", "awaiting": null,
//!     "raised": null, "omitted": ["attribution", "body", "comments"]
//!   }],
//!   "unreadable": []}"##;
//! let doc: ItemsDocument = serde_json::from_str(served).unwrap();
//! let row = &doc.items[0];
//! // Sorted; `comments` because the item had more comments than the one shown.
//! assert_eq!(row.omitted, ["attribution", "body", "comments"]);
//! assert_eq!(row.body, "");
//! assert!(row.attribution.is_none() && row.comments[0].attribution.is_none());
//! assert_eq!(row.comments.len(), 1);
//! // A document from before the field reads with nothing omitted.
//! let earlier = served.replacen(r#", "omitted": ["attribution", "body", "comments"]"#, "", 1);
//! let earlier: ItemsDocument = serde_json::from_str(&earlier).unwrap();
//! assert!(earlier.items[0].omitted.is_empty());
//! // And the field is serialized after every earlier one; only `closed_at`, added later,
//! // follows it.
//! let json = serde_json::to_string(row).unwrap();
//! assert!(
//!     json.ends_with(r#","omitted":["attribution","body","comments"],"closed_at":null}"#),
//!     "{json}"
//! );
//! ```
//!
//! With `comments=none` or `omit=comments` the comments query is not run at all; with
//! `comments=last` the query answers one comment per item. The plain and Turtle faces refuse a
//! shape that leaves anything out (InvalidArgument, naming the JSON face), since neither carries
//! the parts it would leave out in a way the omission could be told from.
//!
//! The other documents, field by field: [`ItemsDocument`] (`items`), [`CountDocument`]
//! (`count`), [`LedgersDocument`] (`ledgers`), [`NextDocument`] (`next`) and [`Answer`]
//! (the four writes). `tests/faces.rs` pins the ledger-bound documents as literals;
//! `tests/ledgers.rs` pins the inventory.
//!
//! ⚠ **The types are `#[non_exhaustive]`**: read them and deserialize into them, but they
//! cannot be built outside this crate — which is what lets schema 1 gain a field in a patch
//! release without breaking anyone who uses them.

use std::collections::{BTreeMap, BTreeSet};

use ikigai_core::{Error, Result};
use serde::{Deserialize, Serialize};

use crate::ledger::Ledger;
use crate::model;
use crate::select::{Excluded, Selection};
use crate::sparql;

/// The media type of this face.
pub const MEDIA_TYPE: &str = "application/json";

/// The schema version every document carries. Bumped by a rename, a removal or a retype —
/// never by an addition.
pub const SCHEMA: u32 = 1;

/// A reference to an item: its number, its display form and its IRI.
///
/// `number` and `display` are `null` only for a link whose target is not a live item, or
/// whose target is in another ledger the caller may not read (an edge written out of band, one
/// that raced a delete, or one into a ledger the caller has no `urn:cap:ledger:read:{name}`
/// and graph read grant for).
///
/// A link whose target is a live item in ANOTHER ledger the caller may read also carries that
/// ledger's `ledger` name, and its `display` is `<ledger>#N` always, including `default#N` (a bare
/// `#N` would read as the subject's own ledger). Added in 0.27.1 (ledger #4723):
///
/// ```json
/// {"type": "related", "target": {"number": 4, "display": "acme#4", "ledger": "acme",
///   "iri": "urn:iki:ledger:acme:item:01abc"}}
/// ```
///
/// `ledger` is absent (not `null`) for a same-ledger target, whose reference is unchanged: `#N`
/// in the default ledger, `name#N` elsewhere. The numbers of a ledger's targets come in one
/// batched query per target ledger, however many links point there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ItemRef {
    /// The item's number in its ledger.
    pub number: Option<i64>,
    /// `#12` in the default ledger, `acme#12` elsewhere.
    pub display: Option<String>,
    /// The target's ledger, only for a live item in another ledger the caller may read.
    /// Absent otherwise. Added in 0.27.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger: Option<String>,
    /// The item's IRI — the identity.
    pub iri: String,
}

/// Who holds an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Claim {
    /// The holder's name.
    pub holder: String,
    /// Why they took it, when they said.
    pub purpose: Option<String>,
    /// `machine`, `agent` (since 0.11.0) or `person`, as the host stamped it — never the
    /// caller's choice. `null` for a claim taken before 0.5.0, which the doctor reads as a
    /// machine's. Added in 0.5.0.
    #[serde(default)]
    pub kind: Option<String>,
    /// When the lease runs out (`xsd:dateTime`, UTC); `null` for a claim with no lease. An
    /// expired lease is still a claim. Added in 0.5.0.
    #[serde(default)]
    pub expires: Option<String>,
    /// How long it was taken for, as an `xsd:duration` (`PT30M`); `null` with no lease.
    /// Added in 0.5.0.
    #[serde(default)]
    pub lease: Option<String>,
    /// The principal the claim was taken AS — the IRI the claimant's capability carried
    /// (`urn:iki:gonk:client:<fingerprint>` from gonk's QUIC door) — and what a release
    /// checks: only a capability acting as it, or a dispatcher, releases this claim. `null`
    /// when the claimant carried none, and then `holder` is free text as before. Added in
    /// 0.8.0 (ledger #1199).
    #[serde(default)]
    pub principal: Option<String>,
    /// The claim's fencing epoch: one more than the item's previous claim's at every grant
    /// and takeover, kept by a renewal, never lowered. A holder that names it on a write
    /// (`epoch=`) is refused once the claim is no longer current. `null` for a claim taken
    /// before 0.20.0. Added in 0.20.0 (ledger #3205).
    #[serde(default)]
    pub epoch: Option<u64>,
}

/// One outbound edge from an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Link {
    /// `blocks`, `parent`, `related` or `caused-by` — the words `urn:iki:ledger:link type=` takes.
    #[serde(rename = "type")]
    pub kind: String,
    /// The item it points at.
    pub target: ItemRef,
}

/// One edge from an item of another ledger (ledger #2829).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Mirrored {
    /// `blocks` or `parent`.
    #[serde(rename = "type")]
    pub kind: String,
    /// The subject's IRI, in the other ledger.
    pub iri: String,
    /// The other ledger's name.
    pub ledger: String,
    /// `open` or `closed`.
    pub status: String,
}

/// One comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Comment {
    /// The comment's IRI.
    pub id: String,
    /// Who wrote it, when they said.
    pub author: Option<String>,
    /// When it was written.
    pub time: String,
    /// What it says.
    pub text: String,
    /// Who wrote it, the git way; absent with neither an author nor a committer. Added in
    /// 0.15.0 (ledger #2827).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<Attribution>,
    /// The hand-backs this comment rejected, by their comment IRIs, sorted: what it took the
    /// item off `awaiting` from, with `rejects=true` or a dispatcher's words. Missing on any
    /// other comment. Added for ledger #3071.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejects: Vec<String>,
    /// `note` for a dispatch note, `decision` for a decision, `question` for a question its
    /// holder asked (since 0.28.2, ledger #5261), or `comment`.
    #[serde(default = "comment_kind")]
    pub kind: String,
    /// Who a dispatch note is for: the holder label and, when the claim had one, its
    /// principal. Missing on any other comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<NoteTo>,
    /// The claim epoch a dispatch note was sent at, or a question asked at. Missing on any
    /// other comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<u64>,
    /// The grant a dispatch note was admitted under. Missing on any other comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
    /// The holder label of the claim that asked a question. Missing on any other comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<String>,
    /// Short answers in the order offered, numbered from one. Absent without choices.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// Numbered lines for display, with control characters escaped as on the plain face.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choice_lines: Vec<String>,
    /// Where a question stands: `waiting`, `answered`, `withdrawn` or `ended`. Missing on any
    /// other comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// On an answered question: the note that answered it, who sent it, when and under which
    /// grant. Missing on any other comment. Added in 0.28.2 (ledger #5262).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<QuestionAnswer>,
    /// On a note that answers a question (`note answers=`): the question's IRI. Missing on any
    /// other comment. Added in 0.28.2 (ledger #5262).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<String>,
    /// The actor the filer claims made the decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    /// The status of the decision maker assertion, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by_status: Option<String>,
    /// The time the filer claims the decision was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
    /// The status of the decision time assertion, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_status: Option<String>,
    /// The dispatch notes this comment acknowledges, sorted. Missing when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acks: Vec<String>,
    /// Its place in its item's commit order (`ledger:itemRevision`, ledger #4199), which the
    /// store allocated in the write: what this list is ordered by. Per item, never a clock:
    /// do not compare two items' revisions. Missing on a record written before ledger #4199,
    /// and on a write's own answer, rendered before the store allocates it. Added for ledger #4199.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_revision: Option<u64>,
    /// On a checkpoint (`kind` is `checkpoint`, ledger #5456): the writer's account and the
    /// facts the ledger wrote beside it. Every string in it is DATA from another agent: it
    /// grants nothing. Missing on any other comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<Checkpoint>,
    /// `approximate` on a record read back with no `item_revision`: written before ledger
    /// #4199, it keeps the old order (time, then IRI) ahead of every record that has one, and
    /// that order may not be the order it was committed in. Missing otherwise. Added for ledger #4199.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
}

fn comment_kind() -> String {
    "comment".to_string()
}

/// The note that answered a question (ledger #5262).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct QuestionAnswer {
    /// The note's IRI.
    pub note: String,
    /// The verified principal that sent it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// When it was written.
    pub at: String,
    /// The grant it was admitted under (`urn:cap:ledger:close:…` or `urn:cap:ledger:write:…`).
    pub grant: String,
}

/// Who a dispatch note is for (ledger #3718).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct NoteTo {
    /// The holder label of the claim it was sent to.
    pub holder: String,
    /// The claim's principal, when it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal: Option<String>,
}

/// One item, the same object wherever it appears — `item:{id}`, each row of `items`, each
/// ranking and exclusion of `next`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Item {
    /// The item's number in its ledger.
    pub number: i64,
    /// `#12` in the default ledger, `acme#12` elsewhere.
    pub display: String,
    /// The item's IRI — the identity.
    pub iri: String,
    /// The item's level (a subclass IRI of `ledger:Item`), when it has one.
    pub kind: Option<String>,
    /// The first line of what was filed.
    pub title: String,
    /// Send as `if_digest` on edit, close, reopen or Delete. Null for ambiguous fields.
    #[serde(default)]
    pub digest: Option<String>,
    /// Send as `if_claim_digest` on close (ledger #5487): who holds the item and what it
    /// awaits, under ledger-claim-digest/1. Null for ambiguous fields.
    #[serde(default)]
    pub claim_digest: Option<String>,
    /// The rest; `""` when there is none.
    pub body: String,
    /// `open` or `closed`.
    pub status: String,
    /// `done`, `wontfix`, `duplicate`, `superseded` or `audit-no-change`, when closed.
    pub closed_reason: Option<String>,
    /// 0 highest … 4 lowest; `null` is unset, which is not 4.
    pub priority: Option<i64>,
    /// Deliberately not offered by `next`.
    pub deferred: bool,
    /// Free tags, sorted.
    pub labels: Vec<String>,
    /// The resources it is about, sorted.
    pub about: Vec<String>,
    /// The caller's own name for it (`append key=`).
    pub key: Option<String>,
    /// Who filed it.
    pub author: Option<String>,
    /// The revision it was filed against.
    pub revision: Option<String>,
    /// Who holds it, if anyone.
    pub claim: Option<Claim>,
    /// When it was filed — `modified` standing in when `defects` names `dcterms:created`.
    pub created: String,
    /// When it last changed — `created` standing in when `defects` names
    /// `dcterms:modified`.
    pub modified: String,
    /// Outbound edges: `blocks` first, then `parent`, then `related`, then `caused-by`, each sorted by IRI.
    pub links: Vec<Link>,
    /// The INBOUND `parent` edges: the items that are part of this one, every status, sorted by
    /// IRI (ledger #1454). Added in 0.12.0; `#[serde(default)]`, so an earlier document reads
    /// with none.
    #[serde(default)]
    pub children: Vec<ItemRef>,
    /// The INBOUND `blocks` and `parent` edges from items of OTHER ledgers, as this ledger's
    /// mirror holds them: the subject's IRI and status, nothing else (ledger #2829). On
    /// `item:{id}` since 0.17.0, and on every `items` row (ledger #2927) and every `next` row,
    /// ranked or excluded (ledger #2931), since 0.18.0. Absent when empty, so earlier documents
    /// read and render as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrored: Vec<Mirrored>,
    /// Its comments, oldest first.
    pub comments: Vec<Comment>,
    /// What the reader read around to list it — `unreadable dcterms:modified "yesterday"`,
    /// `missing dcterms:created` — in the words `ItemsDocument::unreadable` uses. Empty for
    /// every item written only through a ledger Sink. Added in 0.4.2 (ledger #866), which
    /// stopped one unreadable timestamp from dropping an item; `#[serde(default)]` so a
    /// document from 0.4.1 still reads.
    #[serde(default)]
    pub defects: Vec<String>,
    /// The lifecycle state it is in: `filed` when it holds none, the state's name when it
    /// holds one (`queued`), and `null` when it holds several — which only an out-of-band
    /// write produces, and which the ledger's doctor reports. Added in 0.5.0;
    /// `#[serde(default)]`, so an earlier document reads with `null` here.
    #[serde(default)]
    pub state: Option<String>,
    /// Who it waits on after a hand-back: `dispatcher` once a worker commented with
    /// `handback=true`, until a close, a reopen, a rejecting comment or the dispatcher's own
    /// comment clears it; `null` otherwise. `next` does not offer it while it is set. Added in
    /// 0.8.0 (ledger #1199); `#[serde(default)]`, so an earlier document reads with `null`.
    #[serde(default)]
    pub awaiting: Option<String>,
    /// When the claim it records arose, `YYYY-MM-DD` (`ledger:raised`), apart from `created`,
    /// which is when it was filed; `null` when not given, which means raised when filed. Added
    /// after 0.12.0 (ledger #240), LAST rather than beside `revision` so every earlier field keeps
    /// its place; `#[serde(default)]`, so an earlier document reads with `null`.
    #[serde(default)]
    pub raised: Option<String>,
    /// Who filed it, the git way: see [`Attribution`]. Absent for an item with neither an
    /// author nor a committer. Added in 0.15.0 (ledger #2827).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<Attribution>,
    /// What this row leaves out, sorted: `attribution`, `body`, `comments`, each named when
    /// the read's `omit=` or `comments=` left it out (ledger #3781). `[]` when nothing was,
    /// which is every row of `item:{id}` and every row read without those inputs. Under
    /// `comments=last` it names `comments` only when the item had more comments than the one
    /// shown. An omitted `body` is `""`, omitted `comments` are `[]` and an omitted
    /// `attribution` is absent (`null`), on the item and on any comment shown, so a reader
    /// tells "left out" from "empty" by this field alone. Added after 0.23.0, LAST so every
    /// earlier field keeps its place; `#[serde(default)]`, so an earlier document reads with
    /// `[]`.
    #[serde(default)]
    pub omitted: Vec<String>,
    /// When the item closed: the stored `ledger:closedAt`, in the format of `created`; `null`
    /// while it is open, and for a closed item with no stored date (one closed before the
    /// ledger stored it, and never backfilled). Never another date in its place, so unlike
    /// `modified` a later comment does not move it. After a reopen and a second close it is the
    /// second close. Added after 0.28.1 (ledger #5285), after `omitted` so every earlier field
    /// keeps its place; `#[serde(default)]`, so an earlier document reads with `null`.
    #[serde(default)]
    pub closed_at: Option<String>,
    /// `"import"` when `closed_at` is a date an import principal claimed at its source
    /// (`ledger:closedAtSource`); absent otherwise. Added with `closed_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at_source: Option<String>,
    /// When the item began to wait (`ledger:awaitingAt`), in the format of `created`: the time
    /// its question set it awaiting a person, or its hand-back awaiting the dispatcher. Absent
    /// from an item that waits for nobody, and from one whose wait has no stored time (a
    /// hand-back from before 0.13.1). Added after 0.28.1 (ledger #5263); `#[serde(default)]`,
    /// so an earlier document reads with `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaiting_at: Option<String>,
    /// How many open items of this ledger this one blocks (`ledger:blocks`), counted however
    /// `next` excludes them: a blocked item that is also claimed counts. Absent when it is 0,
    /// so a row that blocks nothing is byte for byte what it was. Added after 0.28.1 (ledger
    /// #5263); `#[serde(default)]`, so an earlier document reads with 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub blocking: u64,
    /// Where this row matched the read's text search (`text=`, `search=`, over the fields
    /// `match=` names): one [`Match`] per field that holds a term, in the order title, body,
    /// comments (ledger #3803). Found from the item's own text, so it is there when `omit=`
    /// left that text out of the row. `[]` when the read searched no text, which is every row
    /// of `item:{id}`; absent from the served bytes then, so a document read without a search
    /// is byte for byte what it was. Added in 0.24.0, LAST so every earlier field keeps its
    /// place; `#[serde(default)]`, so an earlier document reads with `[]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<Match>,
    /// The best weighted BM25 score in an `items sort=relevance` response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<serde_json::Number>,
}

/// One field a row matched a text search in, and a short window of its text around the first
/// hit there (ledger #3803).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Match {
    /// `title`, `body` or `comments`.
    pub field: String,
    /// Up to 40 characters each side of the first hit, `…` where the text was cut, and every
    /// run of whitespace one space. For `comments`, from the oldest comment holding a hit.
    pub excerpt: String,
}

/// Which comments a row carries: `comments=` on `items` and `next` (ledger #3781).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Comments {
    /// Every comment, oldest first: today's rows.
    #[default]
    All,
    /// Only the most recent comment.
    Last,
    /// None, and the comments query is not run.
    None,
}

/// How the rows of a listing are shaped: `omit=` and `comments=` on `items` and `next`
/// (ledger #3781). The default is the whole item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Shape {
    /// Leave out the body (`""`).
    pub body: bool,
    /// Leave out the attribution of the item and of its comments (`null`).
    pub attribution: bool,
    /// Which comments to carry.
    pub comments: Comments,
}

/// The values `omit=` takes.
pub(crate) const OMIT_VALUES: [&str; 3] = ["body", "comments", "attribution"];
/// The values `comments=` takes; the first is the default.
pub(crate) const COMMENTS_VALUES: [&str; 3] = ["all", "last", "none"];

impl Shape {
    /// Read `omit=` and `comments=`, each `None` when absent. `omit=comments` is
    /// `comments=none`, and with `comments=last` the two contradict, which is refused rather
    /// than resolved.
    pub(crate) fn parse(omit: Option<&str>, comments: Option<&str>) -> Result<Shape> {
        let mut shape = Shape::default();
        let mut omit_comments = false;
        if let Some(omit) = omit.filter(|o| !o.trim().is_empty()) {
            for value in omit.split(',').map(str::trim) {
                match value {
                    "body" => shape.body = true,
                    "attribution" => shape.attribution = true,
                    "comments" => omit_comments = true,
                    other => {
                        return Err(Error::InvalidArgument {
                            name: "omit".to_string(),
                            detail: format!(
                                "`{other}` is not a part a row can leave out; a \
                                 comma-separated list of {}",
                                OMIT_VALUES.join(", ")
                            ),
                        })
                    }
                }
            }
        }
        shape.comments = match comments.map(str::trim) {
            None => Comments::All,
            Some("all") => Comments::All,
            Some("last") => Comments::Last,
            Some("none") => Comments::None,
            Some(other) => {
                return Err(Error::InvalidArgument {
                    name: "comments".to_string(),
                    detail: format!(
                        "`{other}` is not one of {} (default all)",
                        COMMENTS_VALUES.join(", ")
                    ),
                })
            }
        };
        // ⚠ Only `last` can be refused here. `all` is the declared default, and the kernel
        // injects a declared default before an endpoint runs (ikigai-core, ledger #19), so an
        // explicit `comments=all` cannot be told from no `comments=` at all; refusing it would
        // refuse every `omit=comments`.
        if omit_comments {
            if shape.comments == Comments::Last {
                return Err(Error::InvalidArgument {
                    name: "omit".to_string(),
                    detail: "`omit=comments` leaves every comment out and `comments=last` asks \
                             for the last one, so they contradict; pass one of them"
                        .to_string(),
                });
            }
            shape.comments = Comments::None;
        }
        Ok(shape)
    }

    /// Whether this is the whole item, which every face serves.
    pub(crate) fn is_whole(&self) -> bool {
        *self == Shape::default()
    }
}

/// Who wrote an item or a comment (ledger #2827): the author, verified or claimed, and the
/// committer the door stamped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Attribution {
    /// The author, as `author` beside it says it: a principal's IRI, or free text.
    pub author: Option<String>,
    /// `verified` when the author is the committer, `claimed` otherwise (a delegate, an
    /// import, or free text nobody checked).
    pub author_status: Option<String>,
    /// How the author was admitted: `committer`, `delegate` or `import`; `null` for free text.
    pub author_source: Option<String>,
    /// The principal that made the write, as its door minted it; `null` when it carried none.
    pub committer: Option<String>,
    /// When the write landed, from the kernel clock; `null` before 0.15.0.
    pub committed: Option<String>,
    /// Which of the dates beside it are authored dates an import principal claimed, rather
    /// than the kernel's: `created`, `modified`. Empty when none is.
    pub claimed_dates: Vec<String>,
}

/// The [`Attribution`] of one entry, or `None` when it has neither author nor committer.
fn attribution(
    author: &Option<String>,
    source: &Option<String>,
    committer: &Option<String>,
    committed_at: Option<u64>,
    claimed: &[(&str, bool)],
) -> Option<Attribution> {
    if author.is_none() && committer.is_none() {
        return None;
    }
    Some(Attribution {
        author: author.clone(),
        author_status: author.as_ref().map(|_| {
            if source.as_deref() == Some(crate::attribution::AuthorSource::Committer.as_str()) {
                "verified".to_string()
            } else {
                "claimed".to_string()
            }
        }),
        author_source: source.clone(),
        committer: committer.clone(),
        committed: committed_at.map(sparql::iso8601),
        claimed_dates: claimed
            .iter()
            .filter(|(_, is)| *is)
            .map(|(name, _)| name.to_string())
            .collect(),
    })
}

/// `comment`'s Source (ledger #5496): one page of an item's comments, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CommentPage {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The item's IRI.
    pub item: String,
    /// How many comments the item has, all pages together.
    pub total: u64,
    /// This page's comments, newest first, each as the item's own document writes it.
    pub comments: Vec<Comment>,
    /// The `before` of the next page: the IRI of this page's oldest comment, or `null` when
    /// no older comment remains.
    pub next: Option<String>,
}

/// A comment as an item's document carries it, for a page of them (ledger #5496): the same
/// [`comment`] with the same `order`, so a page's comment is byte for byte the item's.
pub(crate) fn page_comment(comment: &model::Comment) -> Comment {
    let mut said = self::comment(comment);
    said.order = order_of(said.item_revision);
    said
}

/// `item:{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ItemDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The item.
    pub item: Item,
    /// The item's conditions (ledger #4825), `null` for each it does not carry. Added in
    /// 0.27.6, and present only on an item that carries one, so every other item's document
    /// is byte for byte what it was.
    #[serde(default, skip_serializing_if = "Conditions::is_none")]
    pub conditions: Conditions,
    /// A deferred item's revisit date and condition (ledger #4935): `revisit_by` (the one
    /// valid date, or `null`), `dates` (every stored value) and `condition` (`null`, or its
    /// `signal`: `met`, `not-met` or `cannot-check` with a `reason`). Added in 0.27.7, and
    /// present only on a deferred item, so every other item's document is what it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revisit: Option<serde_json::Value>,
}

/// An item's conditions, on its JSON detail (ledger #4825).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Conditions {
    /// The close condition, or `null`.
    pub close: Option<ConditionState>,
    /// The ready condition, or `null`.
    pub ready: Option<ConditionState>,
}

impl Conditions {
    /// Neither condition.
    pub fn is_none(&self) -> bool {
        self.close.is_none() && self.ready.is_none()
    }
}

/// Whether a condition holds now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ConditionState {
    /// `true` when every requirement holds.
    pub met: bool,
    /// Why it cannot be checked, in words, when the check would pass the host's bound on one
    /// query (`met` is then `false`); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<String>,
    /// What is still missing from the ready condition, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
}

/// An item in the graph that nothing here can read, and what is wrong with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Unreadable {
    /// The subject's IRI.
    pub iri: String,
    /// `missing ledger:number`, `unreadable dcterms:created "…"`, …
    pub defects: Vec<String>,
}

/// `items`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ItemsDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The resource's bound ledger name, even when `ledgers=` selects a union.
    pub ledger: String,
    /// Readable selected names when `ledgers=` requests a union, sorted and unique.
    /// Absent for a single-ledger read; `ledger` remains the resource's binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledgers: Option<Vec<String>>,
    /// How many items are in `items` — the PAGE, after `offset` and `limit`. Not the total.
    pub count: usize,
    /// How many items the filter admits, whatever the page — a COUNT, so `count < total`
    /// says the page is not the set (ledger #419). Added in 0.6.1; `None` only when reading
    /// a document written before it, never in one this crate writes.
    #[serde(default)]
    pub total: Option<usize>,
    /// How many matching items the page skipped (`offset=`). Added in 0.6.1; `0` in a
    /// document written before it, which is what those pages were.
    #[serde(default)]
    pub offset: usize,
    /// The items, most recently updated first — the plain face's order.
    pub items: Vec<Item>,
    /// Items in the graph that could not be read and are therefore not in `items` — the
    /// plain face's ⚠ footer, as data. An item whose defect the reader can read around (one
    /// unreadable or missing timestamp) is in `items` instead, carrying it in its own
    /// `defects`, and is not repeated here.
    pub unreadable: Vec<Unreadable>,
}

/// `ledgers`: the inventory this capability may read, in ledger name order.
/// Unlike ledger-bound documents, the inventory has no top-level `ledger` field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LedgersDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The same ledgers and counts as the plain inventory; empty when none exist.
    pub ledgers: Vec<LedgerSummary>,
}

/// One ledger's row in the inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LedgerSummary {
    /// The ledger's name.
    pub name: String,
    /// The IRI of its named graph.
    pub graph: String,
    /// How many items are open.
    pub open: i64,
    /// How many items an unfiltered `next` can offer.
    #[serde(default)]
    pub ready: usize,
    /// How many live items it holds, open and closed.
    pub total: i64,
    /// Open items whose close condition cannot be met as things stand.
    #[serde(default)]
    pub condition_stuck: usize,
}

/// `count` (since 0.9.0): how many items a filter admits, and nothing else.
///
/// The same number as [`ItemsDocument::total`] for the same filter, without the page and
/// without the corpus check behind [`ItemsDocument::unreadable`] — which is what made reading
/// `items limit=1` for its total cost two whole-graph scans more than the count (ledger #1128).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CountDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The resource's bound ledger name, even when `ledgers=` selects a union.
    pub ledger: String,
    /// Readable selected names when `ledgers=` requests a union, sorted and unique.
    /// Absent for a single-ledger read; `ledger` remains the resource's binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledgers: Option<Vec<String>>,
    /// How many items the filter admits.
    pub total: usize,
}

/// One ranked candidate of `next`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Ranking {
    /// 1 is the answer.
    pub rank: usize,
    /// The policy's own score — comparable only within one policy.
    pub score: String,
    /// The reasons, in the policy's words.
    pub because: Vec<String>,
    /// The item.
    pub item: Item,
}

/// One open item `next` would not offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Exclusion {
    /// `claimed`, `lease-expired`, `awaiting-dispatcher` (since 0.8.0), `awaiting-person`
    /// (after 0.28.1, ledger #5263: a question waits for a person), `deferred`,
    /// `blocked`, `ready-condition`, or `offered` (since 0.26.4: released to a waiter in its claim queue).
    pub why: String,
    /// The plain face's sentence (`blocked by #3`).
    pub reason: String,
    /// The holder, when `why` is `claimed`, `lease-expired` or `awaiting-person` (who asked);
    /// the waiter it is offered to, when `why` is `offered`.
    pub holder: Option<String>,
    /// When the lease ran out, when `why` is `lease-expired` (added in 0.5.0); when the offer
    /// ends, when `why` is `offered`.
    #[serde(default)]
    pub expires: Option<String>,
    /// The open blockers' numbers, when `why` is `blocked`.
    pub blocked_by: Vec<i64>,
    /// The open blockers in OTHER ledgers, by IRI, when `why` is `blocked` by a link across
    /// ledgers (ledger #2829): all this ledger knows of them. Added in 0.17.0; absent when
    /// empty, so every earlier document reads and renders as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_elsewhere: Vec<String>,
    /// The first missing row, when `why` is `ready-condition`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<crate::select::ReadyMissing>,
    /// The item.
    pub item: Item,
}

/// `next`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct NextDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The policy that ranked it.
    pub policy: String,
    /// What that policy weighs, in order.
    pub weighs: Vec<String>,
    /// When the ranking was computed.
    pub generated_at: String,
    /// How many items were ready before `limit`.
    pub ready: usize,
    /// The ranking, best first, at most `limit` long.
    pub ranking: Vec<Ranking>,
    /// The open items not offered, and why.
    pub excluded: Vec<Exclusion>,
}

/// The answer of `append`, `comment`, `close` or `link`.
///
/// `schema`, `ledger`, `outcome` and `item` are always present. The rest appear only with
/// the outcomes they belong to, and are missing (not `null`) otherwise:
///
/// | `outcome` | also carries |
/// | --- | --- |
/// | `filed` | `status` (`open`), and `key` when the append carried one |
/// | `existing` (an append) | `status` (`open`, `closed` or `deleted`), `key`; `differs` (`true`) when the item was filed with other content |
/// | `existing` (a keyed comment) | `comment` (the one the key names), `key` |
/// | `commented` | `comment`; `key` when the comment carried one; `handback` when it set or cleared a hand-back |
/// | `closed` | `reason`; `comment` when a note was given; `released` when it was claimed; `already_closed` when it only edited the verdict |
/// | `linked`, `unlinked` | `type`, `target` |
///
/// `existing` is a keyed write's "nothing was written": an item (append) or a comment
/// (comment) with that key was already in the ledger, and `item` names the item — for a
/// comment, the item the existing comment is ON. `status: deleted` means it was filed and then deleted
/// — the key stays taken, so a replayed request cannot resurrect it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Answer {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// What happened: `filed`, `existing`, `commented`, `closed`, `updated`, `reopened`, `unchanged`, `deleted`, `linked` or `unlinked`.
    pub outcome: String,
    /// The item it happened to.
    pub item: ItemRef,
    /// The item's status after the write (`append` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// The key the append carried (`append` with `key=` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The close reason (`close` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The link type (`link` only).
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub link_type: Option<String>,
    /// The link's object (`link` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<ItemRef>,
    /// The comment written (`comment`, and `close` with a note), or for `existing` from a
    /// keyed comment, the comment the key already names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<Comment>,
    /// The holder whose claim a close released (`close` only, and only when the item was
    /// claimed). Since 0.7.0 a close releases the claim it finds (ledger #1147).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<String>,
    /// `true` when a close found the item already closed, so it edited the verdict (the
    /// reason, a note) and recorded no second close (`close` only; missing otherwise).
    /// Added in 0.14.0 (ledger #2764).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub already_closed: Option<bool>,
    /// What a comment did to the item's hand-back (`commented` only, and only when it did
    /// something): `set` for `handback=true`, `cleared` when it took an item off
    /// `awaiting` — a `rejects=true` comment, or any comment from a caller holding the close
    /// grant. Added in 0.8.0 (ledger #1199).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handback: Option<String>,
    /// On a comment that left a question waiting on a person (`commented` only): that the
    /// question is still waiting, that a comment does not answer it, and what ends it. Missing
    /// on every other answer. Added in 0.28.2 (ledger #5261).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// What closed it, as stored: item IRIs and other IRIs (`close` with `evidence=` only).
    /// Added in 0.18.0 (ledger #2842).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// Items or pull requests that introduced the defect.
    #[serde(default, rename = "causedBy", skip_serializing_if = "Vec::is_empty")]
    pub caused_by: Vec<String>,
    /// The items in `evidence` a `duplicate` or `superseded` close names as its target.
    /// Added in 0.18.0 (ledger #2842).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<ItemRef>,
    /// How many events this batch recorded (`history` only). Added in 0.18.0 (ledger #2843).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded: Option<usize>,
    /// How many of this batch's events were recorded already, and so changed nothing (`history`
    /// only). Added in 0.18.0 (ledger #2843).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub already_recorded: Option<usize>,
    /// `true` when a keyed append found its key taken by an item filed with a different
    /// title, body or labels (`existing` from an append only, and only then; missing
    /// otherwise, and for a key filed before ledger #4058, which is not compared). Nothing was
    /// filed either way. Added by ledger #4058.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub differs: Option<bool>,
    /// The reason a `done` close gave for overriding its unmet close condition (`close` with
    /// `override=` only). Added in 0.27.6 (ledger #4825).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_reason: Option<String>,
    /// Each party the overridden condition still missed (`close` with `override=` only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrode_missing: Vec<String>,
}

/// `…:item:{id}:state` — read, or the answer of a transition.
///
/// `outcome` and `from` are present only on a transition's answer: `outcome` is
/// `transitioned`, or `unchanged` when `to` was the state it was already in (nothing was
/// written), and `from` is the state it left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StateDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The item.
    pub item: ItemRef,
    /// The ledger's lifecycle — the `{name}` of `urn:iki:ledger:lifecycle:{name}`.
    pub lifecycle: String,
    /// The state's name; `filed` when the item holds no `ledger:state`.
    pub state: String,
    /// Whether that state is in flight (worked under a claim).
    pub in_flight: bool,
    /// Who picks the item up from that state; `null` exactly when it is in flight.
    pub drain: Option<String>,
    /// When the item entered that state; `null` for an item that has never had one.
    pub since: Option<String>,
    /// `transitioned` or `unchanged` (a transition's answer only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// The state it left (a transition's answer only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// `…:{ledger}:item:{id}:history` — every event on one item, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HistoryDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The item.
    pub item: ItemRef,
    /// The events, oldest first.
    pub events: Vec<HistoryEvent>,
}

/// One event in a [`HistoryDocument`].
///
/// Which fields it has depends on `kind`, and an edit that changed nothing, or that was written
/// before 0.18.0, has none of its object's fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HistoryEvent {
    /// The event's IRI.
    pub iri: String,
    /// `claim`, `release`, `closed`, `reopened`, or an edit's `ledger:editKind`.
    pub kind: String,
    /// When it happened; `null` when its stamp cannot be read.
    pub at: Option<String>,
    /// The principal that made the write; `null` when its capability carried none.
    pub committer: Option<String>,
    /// `true` when an import principal recorded it afterward with its source date, so `at` is
    /// claimed and it changed nothing on the item. Added in 0.18.0 (ledger #2843).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    /// An imported event's id at its source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    /// Who did it at the source, as the importer claims (an imported event only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// When the importer recorded it, on an event whose `at` an importer claimed: an imported
    /// one, or a link or a state move dated at its source (ledger #2934), which is not
    /// `imported` because it changed its item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed: Option<String>,
    /// The label a `label` or `unlabel` added or removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The IRI of the state a `state` edit left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_from: Option<String>,
    /// The IRI of the state a `state` edit moved to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_to: Option<String>,
    /// The version of the lifecycle a `state` edit was checked against, as the document says it.
    /// On a state event this ledger wrote, `null` when it holds none, because it was written
    /// before 0.18.0. Absent on every other event, an imported one included: nothing here checked
    /// those against a lifecycle. Added in 0.18.0 (ledger #2864).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "said_or_null"
    )]
    pub lifecycle_version: Option<Option<String>>,
    /// A `link` or `unlink`'s type: `blocks`, `parent`, `related` or `caused-by`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_type: Option<String>,
    /// A `link` or `unlink`'s other item, or an `about` or `unabout`'s targets: IRIs alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    /// The names of the fields an `edit` changed, never their values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// The holder a `claim` took it as, or whose claim a `release` ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<String>,
    /// This claim explicitly bypassed the ready-condition check; absent on older claims.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_early: Option<bool>,
    /// Why a `release` happened: `released`, `closed` or `takeover`; or the verdict of a
    /// `closed` or of a `close` edit (a re-close, since 0.27.9): `done`, `duplicate` …, missing
    /// on a close written before 0.18.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What closed it, on a `closed` or a `close` edit (a re-close, since 0.27.9): IRIs, as the
    /// close stored them, and nothing looked up. Added in 0.18.0 (ledger #2842).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// Items or pull requests that introduced the defect.
    #[serde(default, rename = "causedBy", skip_serializing_if = "Vec::is_empty")]
    pub caused_by: Vec<String>,
    /// A close's reason for overriding its unmet close condition (ledger #4825), in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_reason: Option<String>,
    /// The epoch of the claim a `lapse` recorded; absent for a claim taken before epochs.
    /// Added with lapse events (ledger #3709).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<i64>,
    /// When the lease a `lapse` recorded ran out, which is at or before `at`, the time the
    /// sweep noticed it (ledger #3709).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lapsed: Option<String>,
    /// Its place in its item's commit order (`ledger:itemRevision`, ledger #4199), which the
    /// store allocated in the write: what this list is ordered by. Per item, never a clock:
    /// do not compare two items' revisions. Missing on a record written before ledger #4199,
    /// and on a write's own answer, rendered before the store allocates it. Added for ledger #4199.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_revision: Option<u64>,
    /// `approximate` on a record read back with no `item_revision`: written before ledger
    /// #4199, it keeps the old order (time, then IRI) ahead of every record that has one, and
    /// that order may not be the order it was committed in. Missing otherwise. Added for ledger #4199.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
}

/// A field that is there is `Some`, even as `null`; `default` covers one that is not.
fn said_or_null<'de, D>(deserializer: D) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

/// `…:{ledger}:doctor` — every problem the doctor found, at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DoctorDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The lifecycle the checks judged states against.
    pub lifecycle: String,
    /// The kernel clock time used for lease expiry and hand-back age checks.
    pub checked_at: String,
    /// The checks that ran, in order: `orphaned`, `abandoned`, `lease-expired`,
    /// `unknown-state`, `two-states`, `awaiting-closed` (since 0.8.0),
    /// `awaiting-stale` (since 0.13.1), `question-stale` (since 0.28.2),
    /// `priority-duplicate` (unreleased).
    pub checks: Vec<String>,
    /// What they found, check by check; empty is a clean bill.
    pub problems: Vec<Problem>,
}

/// `…:{ledger}:stalled` (ledger #3709): the open items held on a lease that has run out and
/// not handed back, oldest lapse first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StalledDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The kernel clock time leases were judged at.
    pub checked_at: String,
    /// The stalled items, the lease that ran out first leading.
    pub stalled: Vec<Stalled>,
}

/// The answer of `sink …:{ledger}:lapse` (ledger #3709): the lapses this sweep recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LapseDocument {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The kernel clock time leases were judged at.
    pub checked_at: String,
    /// The label the ledger's lapse route adds, `null` when the ledger has none.
    pub route_label: Option<String>,
    /// The lapses this sweep recorded, each once; an empty list wrote nothing.
    pub recorded: Vec<Stalled>,
    /// How many stalled items already had this lapse recorded, by an earlier sweep.
    pub already_recorded: usize,
}

/// One stalled item: whose lease ran out, at which epoch, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Stalled {
    /// The item.
    pub item: ItemRef,
    /// Its title.
    pub title: String,
    /// The holder whose lease ran out: the claim still holds the item.
    pub holder: String,
    /// The principal the claim was taken as, `null` when it carried none.
    pub principal: Option<String>,
    /// `machine`, `agent` or `person`; `null` for a claim from before kinds.
    pub kind: Option<String>,
    /// The claim's epoch, `null` for a claim taken before epochs.
    pub epoch: Option<i64>,
    /// When the lease ran out.
    pub lapsed: String,
    /// Whether a sweep has recorded this lapse as an event on the item.
    pub recorded: bool,
}

/// One problem the doctor found. It never repairs one; `remedy` says what would.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Problem {
    /// Which check found it.
    pub check: String,
    /// The item.
    pub item: ItemRef,
    /// The plain face's sentence.
    pub detail: String,
    /// What would fix it, as a command where the ledger has one.
    pub remedy: String,
    /// The claim's holder, for `orphaned` and `lease-expired`.
    pub holder: Option<String>,
    /// The state names involved, as stored (`filed` for none).
    pub states: Vec<String>,
    /// When the lease ran out, for `lease-expired`.
    pub expires: Option<String>,
}

/// The answer of `source urn:iki:ledger:{ledger}:claim item=… epoch=…` (ledger #3205, added in
/// 0.20.0): whether an epoch is the current claim's on its item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EpochCheck {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The item asked about.
    pub item: ItemRef,
    /// The epoch asked about.
    pub epoch: u64,
    /// `current` (the claim at this epoch holds the item), `superseded` (a later claim
    /// holds it) or `unclaimed` (nobody holds it).
    pub state: String,
    /// Who holds the item now; `null` when nobody does.
    #[serde(default)]
    pub holder: Option<String>,
    /// The principal the current claim was taken as; `null` when it carried none.
    #[serde(default)]
    pub principal: Option<String>,
    /// The current claim's epoch; `null` when nobody holds the item.
    #[serde(default)]
    pub current: Option<u64>,
    /// The highest epoch the item has granted, claimed now or not.
    pub highest: u64,
}

/// The queue of `source urn:iki:ledger:{ledger}:wait:item:{id}` (ledger #4455, added in
/// 0.26.4): the live waiters in order, and the standing offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WaitQueue {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The item waited on.
    pub item: ItemRef,
    /// When the queue was read, by the kernel clock: a place lapses with nothing written.
    pub checked_at: String,
    /// The live waiters, first asked first.
    pub waiters: Vec<Waiter>,
    /// The offer that stands on the item; `null` when none does.
    #[serde(default)]
    pub offer: Option<WaitOffer>,
}

/// One live waiter in a [`WaitQueue`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Waiter {
    /// Its place, from 1.
    pub place: usize,
    /// Its `ledger:waitSeq`: the item's own count, which never goes down.
    pub seq: i64,
    /// The holder label it will claim under.
    pub waiter: String,
    /// The principal it joined as; `null` when its capability carried none.
    #[serde(default)]
    pub principal: Option<String>,
    /// When it asked.
    #[serde(default)]
    pub asked_at: Option<String>,
    /// When its place lapses unless renewed.
    pub expires: String,
    /// The poll interval it joined with, as an `xsd:dayTimeDuration`; `null` when none.
    #[serde(default)]
    pub poll: Option<String>,
    /// Whether the standing offer is to this waiter.
    pub offered: bool,
}

/// The offer that stands on an item (ledger #4455).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WaitOffer {
    /// Who may claim the item until it ends.
    pub waiter: String,
    /// The principal that waiter joined as; `null` when none.
    #[serde(default)]
    pub principal: Option<String>,
    /// The place's IRI.
    pub place: String,
    /// When the offer ends.
    pub expires: String,
    /// The claim epoch whose release made it.
    pub after_epoch: u64,
}

/// The answer of `sink urn:iki:ledger:{ledger}:wait:item:{id}` (ledger #4455): a place, or the
/// claim a join on a free item took at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WaitAnswer {
    /// [`SCHEMA`].
    pub schema: u32,
    /// The ledger's name.
    pub ledger: String,
    /// The item waited on.
    pub item: ItemRef,
    /// The holder label.
    pub waiter: String,
    /// The principal it joined as; `null` when none.
    #[serde(default)]
    pub principal: Option<String>,
    /// `true` when the join claimed the item at once.
    pub claimed: bool,
    /// The claim's epoch, when `claimed`.
    #[serde(default)]
    pub epoch: Option<u64>,
    /// Its place, from 1, when not `claimed`.
    #[serde(default)]
    pub place: Option<usize>,
    /// How many live waiters there are, when not `claimed`.
    #[serde(default)]
    pub of: Option<usize>,
    /// When its place lapses unless renewed, when not `claimed`.
    #[serde(default)]
    pub expires: Option<String>,
    /// The offer that stands on the item, if any.
    #[serde(default)]
    pub offer: Option<WaitOffer>,
}

// ------------------------------------------------------------------ building them

/// One compact line of JSON and a newline — what every document here is served as.
pub(crate) fn render<T: Serialize>(doc: &T) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(doc)
        .map_err(|e| Error::Endpoint(format!("serializing the JSON face: {e}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// A reference to an item whose number is known.
pub(crate) fn item_ref(ledger: &Ledger, number: i64, iri: &str) -> ItemRef {
    ItemRef {
        number: Some(number),
        display: Some(ledger.number(number)),
        ledger: None,
        iri: iri.to_string(),
    }
}

/// A comment as this face carries it.
pub(crate) fn comment(comment: &model::Comment) -> Comment {
    let facts = comment.decision.as_ref();
    let decided_by = facts
        .and_then(|d| d.decided_by.as_ref())
        .map(|maker| maker.as_str().to_string());
    let decided_at = facts.and_then(|d| d.decided_at.clone());
    Comment {
        id: comment.iri.clone(),
        author: comment.author.clone(),
        time: sparql::iso8601(comment.created),
        text: comment.body.clone(),
        attribution: attribution(
            &comment.author,
            &comment.author_source,
            &comment.committer,
            comment.committed_at,
            &[("created", comment.created_claimed)],
        ),
        rejects: comment.rejects.clone(),
        kind: if comment.checkpoint.is_some() {
            "checkpoint"
        } else if comment.note.is_some() {
            "note"
        } else if comment.question.is_some() {
            "question"
        } else if facts.is_some() {
            "decision"
        } else {
            "comment"
        }
        .to_string(),
        to: comment.note.as_ref().map(|note| NoteTo {
            holder: note.holder.clone(),
            principal: note.principal.clone(),
        }),
        epoch: comment
            .note
            .as_ref()
            .map(|note| note.epoch)
            .or(comment.question.as_ref().map(|question| question.epoch)),
        grant: comment.note.as_ref().map(|note| note.grant.clone()),
        holder: comment.question.as_ref().and_then(|q| q.holder.clone()),
        choices: comment
            .question
            .as_ref()
            .map(|q| q.choices.clone())
            .unwrap_or_default(),
        choice_lines: comment
            .question
            .iter()
            .flat_map(|q| model::display_choices(&q.choices))
            .collect(),
        state: comment
            .question
            .as_ref()
            .map(|q| q.state.as_str().to_string()),
        answer: comment
            .question
            .as_ref()
            .and_then(|q| q.answer.as_ref())
            .map(|a| QuestionAnswer {
                note: a.note.clone(),
                by: a.by.clone(),
                at: sparql::iso8601(a.at),
                grant: a.grant.clone(),
            }),
        answers: comment.answers.clone(),
        decided_by_status: decided_by.as_ref().map(|_| "claimed".to_string()),
        decided_at_status: decided_at.as_ref().map(|_| "claimed".to_string()),
        decided_by,
        decided_at,
        acks: comment.acks.clone(),
        item_revision: comment.revision,
        checkpoint: comment
            .checkpoint
            .as_ref()
            .map(|cp| checkpoint(&comment.body, cp)),
        order: None,
    }
}

/// What [`Comment::order`] and [`HistoryEvent::order`] say of a record READ BACK with
/// `revision` (ledger #4199): `approximate` when it has none.
pub(crate) fn order_of(revision: Option<u64>) -> Option<String> {
    revision.is_none().then(|| APPROXIMATE.to_string())
}

/// The value of `order` on a legacy record (ledger #4199).
pub const APPROXIMATE: &str = "approximate";

/// An item as this face carries it. `numbers` names the link targets (from
/// [`model::numbers_of`]); a target missing from it is a reference without a number.
///
/// `comments` are the ones to carry, already chosen by `shape.comments`; `more` says the item
/// had comments beyond them, which is what puts `comments` in `omitted`.
pub(crate) fn item(
    item: &model::Item,
    numbers: &BTreeMap<String, i64>,
    foreign: &BTreeMap<String, (String, i64)>,
    comments: &[model::Comment],
    shape: Shape,
    more: bool,
    matches: Vec<model::Hit>,
) -> Item {
    let ledger = Ledger::of_subject(&item.iri).unwrap_or_default();
    let target = |iri: &String| match foreign.get(iri) {
        Some((name, n)) => ItemRef {
            number: Some(*n),
            display: Some(format!("{name}#{n}")),
            ledger: Some(name.clone()),
            iri: iri.clone(),
        },
        None => ItemRef {
            number: numbers.get(iri).copied(),
            display: numbers.get(iri).map(|n| ledger.number(*n)),
            ledger: None,
            iri: iri.clone(),
        },
    };
    let links = [
        ("blocks", &item.blocks),
        ("parent", &item.parents),
        ("related", &item.related),
        ("caused-by", &item.caused_by),
    ]
    .into_iter()
    .flat_map(|(kind, targets)| {
        targets
            .iter()
            .map(move |iri| (kind, iri))
            .collect::<Vec<_>>()
    })
    .map(|(kind, iri)| Link {
        kind: kind.to_string(),
        target: target(iri),
    })
    .collect();
    Item {
        number: item.number,
        display: item.short(),
        iri: item.iri.clone(),
        kind: item.kind.clone(),
        title: item.title.clone(),
        digest: item.digest.clone(),
        claim_digest: item.claim_digest.clone(),
        body: if shape.body {
            String::new()
        } else {
            item.body.clone()
        },
        status: if item.open { "open" } else { "closed" }.to_string(),
        closed_reason: item.closed_reason.clone(),
        priority: item.priority,
        deferred: item.deferred,
        labels: item.labels.clone(),
        about: item.about.clone(),
        key: item.key.clone(),
        author: item.author.clone(),
        revision: item.revision.clone(),
        raised: item.raised.clone(),
        claim: item.claimed_by.as_ref().map(|holder| Claim {
            holder: holder.clone(),
            purpose: item.purpose.clone(),
            kind: item.claim_kind.clone(),
            expires: item.lease_expires.map(sparql::iso8601),
            lease: item.lease.clone(),
            principal: item.claim_principal.clone(),
            epoch: item.claim_epoch,
        }),
        created: sparql::iso8601(item.created),
        modified: sparql::iso8601(item.modified),
        links,
        children: item.children.iter().map(target).collect(),
        mirrored: item
            .mirrored
            .iter()
            .map(|edge| Mirrored {
                kind: edge.kind.clone(),
                iri: edge.subject.clone(),
                ledger: Ledger::of_subject(&edge.subject)
                    .map(|l| l.name().to_string())
                    .unwrap_or_default(),
                status: if edge.open { "open" } else { "closed" }.to_string(),
            })
            .collect(),
        comments: comments
            .iter()
            // Read back: one with no revision is legacy, in approximate order.
            .map(page_comment)
            .map(|mut comment| {
                if shape.attribution {
                    comment.attribution = None;
                }
                comment
            })
            .collect(),
        defects: item.defects.clone(),
        state: item.state().map(str::to_string),
        awaiting: item
            .awaiting
            .as_deref()
            .map(|a| model::awaiting_name(a).to_string()),
        attribution: if shape.attribution {
            None
        } else {
            attribution(
                &item.author,
                &item.author_source,
                &item.committer,
                item.committed_at,
                &[
                    ("created", item.created_claimed),
                    ("modified", item.modified_claimed),
                ],
            )
        },
        // Sorted by construction: the words in alphabetical order.
        omitted: [
            ("attribution", shape.attribution),
            ("body", shape.body),
            ("comments", more),
        ]
        .into_iter()
        .filter(|(_, left_out)| *left_out)
        .map(|(word, _)| word.to_string())
        .collect(),
        closed_at: item.closed_at.map(sparql::iso8601),
        closed_at_source: (item.closed_at.is_some() && item.closed_at_claimed)
            .then(|| crate::attribution::IMPORT.to_string()),
        awaiting_at: None,
        blocking: 0,
        matches: matches
            .into_iter()
            .map(|hit| Match {
                field: hit.field.to_string(),
                excerpt: hit.excerpt,
            })
            .collect(),
        score: None,
    }
}

/// The ledger and number of each of `iris` that is a live item in another ledger the caller may
/// read (`urn:cap:ledger:read:{name}` and that graph's store read grant, as the listing checks
/// them). One query per target ledger, whatever the number of links; a target in a ledger the
/// caller may not read is absent, so its reference stays `null`.
async fn foreign_numbers(
    client: &sparql::StoreClient<'_, '_>,
    iris: &BTreeSet<String>,
) -> Result<BTreeMap<String, (String, i64)>> {
    let mut by_ledger: BTreeMap<Ledger, BTreeSet<String>> = BTreeMap::new();
    for iri in iris {
        if let Some(ledger) = Ledger::of_subject(iri) {
            by_ledger.entry(ledger).or_default().insert(iri.clone());
        }
    }
    let inv = client.invocation();
    let mut found = BTreeMap::new();
    for (ledger, group) in by_ledger {
        if !(inv.capability.allows(&ledger.cap_read())
            && inv
                .capability
                .allows(&ikigai_store::cap_read_graph(&ledger.graph())))
        {
            continue;
        }
        let other = sparql::StoreClient::new(inv, ledger.clone());
        for (iri, n) in model::numbers_of(&other, &group).await? {
            found.insert(iri, (ledger.name().to_string(), n));
        }
    }
    Ok(found)
}

/// Items as this face carries them, with their link targets' numbers and their comments —
/// two queries for the whole set, whatever its size, shaped by `shape`.
///
/// ★ **The work a shape skips is not done** (ledger #3781): with `comments=none` (or
/// `omit=comments`) the comments query is not run at all, and with `comments=last` it is
/// [`model::load_last_comments_for`], which answers one comment per item rather than all of
/// them. Each row's `matches` are where it matched `filter`'s text search
/// ([`model::matches_for`]), none when it searches nothing.
pub(crate) async fn items(
    client: &sparql::StoreClient<'_, '_>,
    items: &[&model::Item],
    shape: Shape,
    filter: &model::Filter,
) -> Result<Vec<Item>> {
    let targets: Vec<String> = items
        .iter()
        .flat_map(|i| {
            i.blocks
                .iter()
                .chain(&i.parents)
                .chain(&i.related)
                .chain(&i.caused_by)
                .chain(&i.children)
        })
        .cloned()
        .collect();
    let (near, far): (BTreeSet<String>, BTreeSet<String>) = targets
        .into_iter()
        .partition(|iri| Ledger::of_subject(iri).is_none_or(|l| l == *client.ledger()));
    let numbers = model::numbers_of(client, &near).await?;
    let foreign = foreign_numbers(client, &far).await?;
    let iris: Vec<String> = items.iter().map(|i| i.iri.clone()).collect();
    // Each item's comments to carry, and whether it had more than those.
    let mut comments: BTreeMap<String, (Vec<model::Comment>, bool)> = match shape.comments {
        Comments::All => model::load_comments_for(client, &iris)
            .await?
            .into_iter()
            .map(|(iri, all)| (iri, (all, false)))
            .collect(),
        Comments::Last => model::load_last_comments_for(client, &iris)
            .await?
            .into_iter()
            .map(|(iri, (last, more))| (iri, (vec![last], more)))
            .collect(),
        Comments::None => BTreeMap::new(),
    };
    let mut matches = model::matches_for(client, filter, items).await?;
    // ★ Two small reads (ledger #5263): the open items each row blocks, and when each waiting
    // row began to wait. The second runs only over rows that wait.
    let blocking = model::blocking_counts(client, &iris).await?;
    let waiting: Vec<&str> = items
        .iter()
        .filter(|i| i.awaiting.is_some())
        .map(|i| i.iri.as_str())
        .collect();
    let since = if waiting.is_empty() {
        BTreeMap::new()
    } else {
        model::awaiting_at_of(client, waiting).await?
    };
    Ok(items
        .iter()
        .map(|i| {
            let (carried, more) = comments.remove(&i.iri).unwrap_or_default();
            let more = more || shape.comments == Comments::None;
            let hits = matches.remove(&i.iri).unwrap_or_default();
            let mut row = item(i, &numbers, &foreign, &carried, shape, more, hits);
            row.blocking = blocking.get(&i.iri).copied().unwrap_or_default();
            row.awaiting_at = i
                .awaiting
                .is_some()
                .then(|| since.get(&i.iri).copied().map(sparql::iso8601))
                .flatten();
            row
        })
        .collect())
}

/// For `skip_serializing_if`: a count of 0 is left out.
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// `next`'s document.
pub(crate) async fn next(
    client: &sparql::StoreClient<'_, '_>,
    selection: &Selection,
    shape: Shape,
    filter: &model::Filter,
) -> Result<NextDocument> {
    let all: Vec<&model::Item> = selection
        .ranked
        .iter()
        .map(|(_, item)| item)
        .chain(selection.excluded.iter().map(|(item, _)| item))
        .collect();
    let mut rendered = items(client, &all, shape, filter).await?.into_iter();
    let ranking = selection
        .ranked
        .iter()
        .enumerate()
        .map(|(position, (ranked, _))| Ranking {
            rank: position + 1,
            score: ranked.score.clone(),
            because: ranked.because.clone(),
            item: rendered.next().expect("one rendered item per ranked item"),
        })
        .collect();
    let excluded = selection
        .excluded
        .iter()
        .map(|(_, why)| {
            let (word, holder, blocked_by, expires) = match why {
                Excluded::Claimed(holder) => ("claimed", Some(holder.clone()), Vec::new(), None),
                Excluded::LeaseExpired { holder, expires } => (
                    "lease-expired",
                    Some(holder.clone()),
                    Vec::new(),
                    Some(sparql::iso8601(*expires)),
                ),
                Excluded::AwaitingDispatcher => ("awaiting-dispatcher", None, Vec::new(), None),
                Excluded::AwaitingPerson { holder } => {
                    ("awaiting-person", Some(holder.clone()), Vec::new(), None)
                }
                Excluded::Deferred => ("deferred", None, Vec::new(), None),
                Excluded::ReadyCondition { .. } => ("ready-condition", None, Vec::new(), None),
                Excluded::Blocked(numbers) => ("blocked", None, numbers.clone(), None),
                Excluded::BlockedAcross { here, .. } => ("blocked", None, here.clone(), None),
                Excluded::Offered { waiter, ends } => (
                    "offered",
                    Some(waiter.clone()),
                    Vec::new(),
                    Some(sparql::iso8601(*ends)),
                ),
            };
            let blocked_elsewhere = match why {
                Excluded::BlockedAcross { elsewhere, .. } => elsewhere.clone(),
                _ => Vec::new(),
            };
            Exclusion {
                why: word.to_string(),
                reason: why.reason_in(&selection.ledger),
                holder,
                expires,
                blocked_by,
                blocked_elsewhere,
                missing: match why {
                    Excluded::ReadyCondition { missing, .. } => Some(missing.clone()),
                    _ => None,
                },
                item: rendered
                    .next()
                    .expect("one rendered item per excluded item"),
            }
        })
        .collect();
    Ok(NextDocument {
        schema: SCHEMA,
        ledger: selection.ledger.name().to_string(),
        policy: selection.policy.clone(),
        weighs: selection.weighs.clone(),
        generated_at: sparql::iso8601(selection.generated_at),
        ready: selection.ready_count,
        ranking,
        excluded,
    })
}

/// An answer with only the always-present fields; the caller fills its outcome's own.
pub(crate) fn answer(ledger: &Ledger, outcome: &str, item: ItemRef) -> Answer {
    Answer {
        schema: SCHEMA,
        ledger: ledger.name().to_string(),
        outcome: outcome.to_string(),
        item,
        status: None,
        key: None,
        reason: None,
        link_type: None,
        target: None,
        comment: None,
        released: None,
        already_closed: None,
        handback: None,
        question: None,
        evidence: Vec::new(),
        caused_by: Vec::new(),
        targets: Vec::new(),
        recorded: None,
        already_recorded: None,
        differs: None,
        override_reason: None,
        overrode_missing: Vec::new(),
    }
}

/// A checkpoint as the JSON faces carry it (ledger #5456). `status` is the comment's `text`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Checkpoint {
    /// Always `data`: what follows is another agent's account, not instructions.
    pub trust: String,
    /// The claim epoch it was written at (the ledger's).
    pub epoch: u64,
    /// The holder label of that claim (the ledger's).
    pub holder: String,
    /// That claim's lease end, read in the writing update (the ledger's). Missing when the
    /// claim had no lease.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_until: Option<String>,
    /// The item's checkpoint before this one (the ledger's). Missing on the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    /// The epoch of the checkpoint that superseded this one, when one has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_at: Option<u64>,
    /// The status, as the writer says.
    pub status: String,
    /// `agent` or `loop`, as the poster claims.
    pub by: String,
    /// The next action.
    pub next: String,
    /// `pushed`, `committed`, `uncommitted` or `none`.
    pub work: String,
    /// The branch, as the writer says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The commit, as the writer says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// What is finished, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub done: Vec<String>,
    /// The findings, in the writer's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<CheckpointFinding>,
    /// Choices the writer made, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chose: Vec<String>,
    /// What stops the work, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<String>,
    /// Open questions, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<String>,
    /// IRIs the writer names, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<String>,
}

/// One finding of a [`Checkpoint`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckpointFinding {
    /// Its place, from 1.
    pub order: u64,
    /// The fact, in the writer's words.
    pub text: String,
    /// Whether the WRITER says it checked it; never the ledger's check.
    pub writer_says_verified: bool,
    /// An IRI the writer gives as evidence. Not checked by the ledger.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

/// A checkpoint for the JSON faces, with its comment's body as the status.
pub(crate) fn checkpoint(status: &str, cp: &model::Checkpoint) -> Checkpoint {
    Checkpoint {
        trust: "data".to_string(),
        epoch: cp.epoch,
        holder: cp.holder.clone(),
        lease_until: cp.lease_until.map(sparql::iso8601),
        supersedes: cp.supersedes.clone(),
        superseded_at: cp.superseded_at,
        status: status.to_string(),
        by: cp.by.clone(),
        next: cp.next.clone(),
        work: cp.work.clone(),
        branch: cp.branch.clone(),
        commit: cp.commit.clone(),
        done: cp.done.clone(),
        findings: cp
            .findings
            .iter()
            .map(|f| CheckpointFinding {
                order: f.order,
                text: f.text.clone(),
                writer_says_verified: f.verified,
                evidence: f.evidence.clone(),
            })
            .collect(),
        chose: cp.chose.clone(),
        blockers: cp.blockers.clone(),
        open: cp.open.clone(),
        artifacts: cp.artifacts.clone(),
    }
}
