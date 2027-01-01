//! What an item is, how one is read out of the store, and the two faces it wears.
//!
//! The filters live HERE, in the query — not in an ordering policy. That is kata's one
//! structural idea worth copying outright: readiness (open, unclaimed, unblocked, not
//! deferred, has these labels, has none of those) is a *filter*, and keeping it there is
//! why a ranking policy can be a dozen lines instead of a rules engine.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use ikigai_core::{Error, Result};
use oxrdf::{Graph, Literal, NamedNode, Triple};

use crate::ledger::Ledger;
use crate::sparql::{self, literal, Row, StoreClient};
use crate::vocabulary as v;

/// Which items a read is asking for. Every field narrows; an empty filter is
/// "everything, open first".
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Filter {
    /// `open`, `closed`, or `all`.
    pub status: Status,
    /// Inclusive lower bound on the item modification timestamp.
    pub modified_since: Option<String>,
    /// Inclusive lower bound on the item creation timestamp.
    pub created_since: Option<String>,
    /// A specific item class — the LEVEL. `None` means every level, which is what
    /// asserting the base class on every item buys: "everything in the ledger" is one
    /// triple pattern, and scoping to a level is one more.
    pub kind: Option<String>,
    /// Must carry ALL of these labels.
    pub labels: Vec<String>,
    /// Must carry NONE of these labels.
    pub without: Vec<String>,
    /// Must match ANY of these priorities (0–4); `None` means no priority triple.
    /// An empty list imposes no constraint.
    pub priority: Vec<Option<u8>>,
    /// Must match NONE of these priorities; `None` excludes items without a priority.
    pub without_priority: Vec<Option<u8>>,
    /// Must be `ledger:about` this resource IRI.
    pub about: Option<String>,
    /// Must be a child of this item: carry `ledger:parent` to this item IRI (ledger #1454).
    /// An IRI, never a number: the endpoints resolve `parent=12` / `parent=#12` to the item's
    /// IRI before the filter is built, exactly as they resolve `item=`. Added in 0.12.0.
    pub parent: Option<String>,
    /// Must carry this `ledger:key` — the caller's own name for the item. At most one item
    /// in a ledger carries a given key, so this is a lookup wearing a filter's clothes; it
    /// is a filter so that `items key=` composes with the others (`status` included: the
    /// default `open` hides a closed item, exactly as it does for `about`).
    pub key: Option<String>,
    /// `any` (no constraint), `none` (unclaimed only), or a holder's name.
    pub holder: Holder,
    /// Must wait on this party (`ledger:awaiting`), as its IRI:
    /// [`AWAITING_PERSON`](crate::vocabulary::iri::AWAITING_PERSON) for `items awaiting=person`,
    /// [`AWAITING_DISPATCHER`](crate::vocabulary::iri::AWAITING_DISPATCHER) for
    /// `awaiting=dispatcher` (ledger #5263). `None` imposes no constraint.
    pub awaiting: Option<String>,
    /// Whether deferred items are included.
    pub deferred: Deferred,
    /// The caller's calendar date for [`Deferred::Due`], `YYYY-MM-DD`, never a clock.
    pub as_of: Option<String>,
    /// For [`Deferred::Triggered`] and [`Deferred::Uncheckable`]: the items whose revisit
    /// condition the endpoint found met, or found it could not check, as validated `<iri>`
    /// terms separated by spaces (ledger #4935). Set by the endpoint, never by a caller.
    pub(crate) revisit_items: Option<String>,
    /// A case-insensitive substring of the title, or of the fields `search.fields` names.
    /// ONE substring, spaces and all: `search.words` is the several-words form.
    pub text: Option<String>,
    /// Where `text` and the search words look, the words themselves, and how they match
    /// (ledger #3803). The default is `text` over the title alone, which is the query this
    /// crate built before the search existed.
    pub search: Search,
    /// At most this many rows. Applied by the query; a ranking applies its own limit
    /// AFTER ranking, never before (kata's `ready --limit N` truncates by recency and
    /// then ranks, so "highest priority" silently means "best of the N most recent").
    pub limit: usize,
    /// How many matching items to skip before the page starts, in the listing's order — the
    /// other half of a page (ledger #419). Counted in ITEMS, never in result rows: an item a
    /// hand edit gave two values of one property is two rows, and a row offset would split it
    /// across two pages.
    pub offset: usize,
}

/// The text search half of a [`Filter`]: `match=`, `search=`, `search_mode=` and
/// `whole_word=` on `items`, `count` and `next` (ledger #3803).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Search {
    /// Which fields `text` and `words` are looked for in. Never empty.
    pub fields: Fields,
    /// Space-separated words, each required unless `any`. Empty is no constraint.
    pub words: Vec<String>,
    /// Any word matching is enough (`search_mode=any`); otherwise every word must.
    pub any: bool,
    /// Match at word boundaries, through `REGEX` with `\b`, rather than as a substring.
    pub whole_word: bool,
    /// Adjacent words, in order, within one of the selected fields.
    pub phrase: Option<String>,
    // Validated RDF terms for the subjects that could satisfy the lead search group.
    pub(crate) candidates: Option<String>,
}

/// The fields a [`Search`] looks in: `match=`, a comma-separated subset of `title`, `body`
/// and `comments` (the body of any comment on the item). The default is the title alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Fields {
    /// The item's title.
    pub title: bool,
    /// The item's body.
    pub body: bool,
    /// The body of any comment on the item.
    pub comments: bool,
}

impl Default for Fields {
    fn default() -> Self {
        Fields {
            title: true,
            body: false,
            comments: false,
        }
    }
}

/// The values `match=` takes, in the order `matches` lists them.
pub const MATCH_VALUES: [&str; 3] = ["title", "body", "comments"];

impl Fields {
    /// Read `match=`: a comma-separated subset of [`MATCH_VALUES`], `None` when absent. An
    /// empty entry or an unknown field is refused, and so is a list that names none.
    pub fn parse(value: Option<&str>) -> Result<Fields> {
        let Some(value) = value else {
            return Ok(Fields::default());
        };
        let mut fields = Fields {
            title: false,
            body: false,
            comments: false,
        };
        for name in value.split(',').map(str::trim) {
            match name {
                "title" => fields.title = true,
                "body" => fields.body = true,
                "comments" => fields.comments = true,
                other => {
                    return Err(Error::InvalidArgument {
                        name: "match".to_string(),
                        detail: format!(
                            "`{other}` is not a field the text can be looked for in; a \
                             comma-separated list of {} (default title)",
                            MATCH_VALUES.join(", ")
                        ),
                    })
                }
            }
        }
        Ok(fields)
    }

    /// The fields named, in [`MATCH_VALUES`] order.
    pub fn names(&self) -> Vec<&'static str> {
        [
            ("title", self.title),
            ("body", self.body),
            ("comments", self.comments),
        ]
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(name, _)| name)
        .collect()
    }
}

/// The search modes `search_mode=` takes; the first is the default.
pub const SEARCH_MODE_VALUES: [&str; 2] = ["all", "any"];

impl Filter {
    /// Whether this filter searches text at all: `text` or any word.
    pub fn searches(&self) -> bool {
        self.text.is_some() || !self.search.words.is_empty() || self.search.phrase.is_some()
    }

    /// The search as groups that must ALL match, each matched by ANY of its terms: `text` is
    /// a group of one, each word is a group of one, and under `any` the words are one group.
    fn groups(&self) -> Vec<Vec<&str>> {
        let mut groups: Vec<Vec<&str>> = self.text.iter().map(|t| vec![t.as_str()]).collect();
        if self.search.any {
            if !self.search.words.is_empty() {
                groups.push(self.search.words.iter().map(String::as_str).collect());
            }
        } else {
            groups.extend(self.search.words.iter().map(|w| vec![w.as_str()]));
        }
        groups
    }

    /// Whether the search is `text=` over the title alone and nothing more, which is served by
    /// the clause this crate has always written, unchanged.
    fn is_title_text(&self) -> bool {
        self.search.words.is_empty()
            && !self.search.whole_word
            && self.search.phrase.is_none()
            && self.search.fields == Fields::default()
    }

    /// Every term searched for, `text` first, for finding where a row matched.
    pub(crate) fn terms(&self) -> Vec<&str> {
        self.groups().into_iter().flatten().collect()
    }

    /// Whether a single RDF value contributes a hit or a score to this item search.
    pub(crate) fn hit_test(&self, hay: &str) -> String {
        let terms = self.terms();
        [
            (!terms.is_empty()).then(|| terms_test(hay, &terms, self.search.whole_word)),
            self.search
                .phrase
                .as_ref()
                .map(|phrase| phrase_test(hay, &phrase_pattern(phrase))),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" || ")
    }
}

/// The status half of a [`Filter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    /// Open items only — the default, because a ledger's default question is "what is
    /// still true".
    #[default]
    Open,
    /// Closed items only.
    Closed,
    /// Both.
    All,
}

/// The claim half of a [`Filter`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Holder {
    /// No constraint.
    #[default]
    Any,
    /// Unclaimed only — what the ready set means.
    None,
    /// Held by this holder.
    Named(String),
}

/// The deferral half of a [`Filter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Deferred {
    /// No constraint.
    #[default]
    Include,
    /// Not deferred — what the ready set means.
    Exclude,
    /// Deferred only, so "what did I put off" is answerable.
    Only,
    /// Deferred, with one valid `revisitBy` on or before [`Filter::as_of`] (ledger #4916).
    Due,
    /// Deferred, with no `revisitBy` at all: never due, listed apart.
    Undated,
    /// Deferred, with a `revisitBy` that is not exactly one valid date, or a revisit condition
    /// that cannot be checked: reported, never due nor triggered (ledger #4935).
    Uncheckable,
    /// Deferred, with a revisit condition (`ledger:revisitWhen`) that holds now (ledger #4935).
    Triggered,
}

/// One item, as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Item {
    /// The stable IRI. The identity.
    pub iri: String,
    /// The item's specific class, when it has one beyond `ledger:Item` — its LEVEL.
    ///
    /// ★ The hierarchy is types, not a column. A decision record, an issue, a review
    /// finding and a state transition have different scope and granularity and therefore
    /// different shapes; what they share is the plumbing. Every item also asserts the
    /// base class, so a query over "the ledger" needs no union and a new level needs no
    /// change here.
    pub kind: Option<String>,
    /// The human-facing short id. A label, never the identity.
    pub number: i64,
    /// The first line of what was filed.
    pub title: String,
    /// The derived digest of the six replaceable fields, absent for ambiguous data.
    pub digest: Option<String>,
    /// The derived digest of who holds the item and what it awaits (ledger #5487): holder,
    /// principal, claim epoch and awaiting, never the lease's end. Absent for ambiguous data.
    pub claim_digest: Option<String>,
    /// Everything after the first blank line of what was filed.
    pub body: String,
    /// Open or closed.
    pub open: bool,
    /// The close reason's short name, when closed.
    pub closed_reason: Option<String>,
    /// 0 highest … 4 lowest. `None` is unset, and unset is not 4.
    pub priority: Option<i64>,
    /// Open, unblocked, unclaimed — and still deliberately not offered.
    pub deferred: bool,
    /// Who filed it.
    pub author: Option<String>,
    /// The revision the item was filed against.
    pub revision: Option<String>,
    /// When the claim it records arose, `YYYY-MM-DD` (`ledger:raised`, an `xsd:date`): apart
    /// from `created`, which is when it was filed. `None` when it was not given, which means
    /// raised when filed (ledger #240).
    pub raised: Option<String>,
    /// The caller's own name for the item (`append key=`), unique per ledger.
    pub key: Option<String>,
    /// Who holds it, if anyone.
    pub claimed_by: Option<String>,
    /// Why the holder took it.
    pub purpose: Option<String>,
    /// The holder's kind, `machine`, `agent` or `person`, as the HOST stamped it (see
    /// [`crate::claim`]). `None` for a claim taken before kinds existed, which the doctor
    /// reads as a machine's.
    pub claim_kind: Option<String>,
    /// How long the claim was taken for, as an `xsd:duration` (`PT30M`); `None` for a claim
    /// held until released.
    pub lease: Option<String>,
    /// When the lease runs out (ms since the epoch). Expired is `lease_expires <= now` on the
    /// kernel's clock, and an expired lease is still a claim: never silently free.
    pub lease_expires: Option<u64>,
    /// The principal the claim was taken AS (`ledger:claimPrincipal`): the one principal the
    /// claimant's capability carried, beside [`claimed_by`](Item::claimed_by), the holder's
    /// free-text label. `None` for a claim taken without one (a host without principals, root,
    /// or a claim from before 0.8.0), which any claim-grant holder may release as before.
    pub claim_principal: Option<String>,
    /// The fencing epoch of the item's latest claim (`ledger:claimEpoch`, ledger #3205): one
    /// more than the one before at every grant and takeover, kept by a renewal, and never
    /// lowered, also across a release and a close. While [`claimed_by`](Item::claimed_by) is
    /// set it is the current claim's; `None` on an item never claimed since 0.20.0.
    pub claim_epoch: Option<u64>,
    /// Who the item waits on (`ledger:awaiting`), as stored:
    /// [`AWAITING_DISPATCHER`](crate::vocabulary::iri::AWAITING_DISPATCHER) after
    /// `comment handback=true`, or [`AWAITING_PERSON`](crate::vocabulary::iri::AWAITING_PERSON)
    /// after the holder asked a question (`comment asks=true`, since 0.28.2, ledger #5261).
    /// `next` does not offer an item that has one (ledger #1199).
    pub awaiting: Option<String>,
    /// How [`author`](Item::author) was admitted (`ledger:authorSource`, ledger #2827):
    /// `committer` (verified), `delegate` or `import` (claimed). `None` for a free-text
    /// author, which is a claim nobody checked. See [`crate::attribution`].
    pub author_source: Option<String>,
    /// The principal that filed the item (`ledger:committer`), as its door minted it. `None`
    /// for a write without a principal, or an item filed before 0.15.0.
    pub committer: Option<String>,
    /// When the filing landed (`ledger:committedAt`), from the kernel clock.
    pub committed_at: Option<u64>,
    /// Whether [`created`](Item::created) is an authored date an import principal claimed.
    pub created_claimed: bool,
    /// Whether [`modified`](Item::modified) is still an authored date an import principal
    /// claimed: true only until the next write stamps the kernel's time.
    pub modified_claimed: bool,
    /// When the item last closed (`ledger:closedAt`), milliseconds since the epoch: `None` while
    /// it is open, and for a closed item with no readable stored date. Never stood in for by
    /// another date (ledger #5285). A close replaces it and a reopen retracts it, so the store
    /// holds at most one; should an out-of-band write leave several, the latest is read.
    pub closed_at: Option<u64>,
    /// Whether [`closed_at`](Item::closed_at) is a date an import principal claimed
    /// (`ledger:closedAtSource "import"`).
    pub closed_at_claimed: bool,
    /// Milliseconds since the epoch.
    ///
    /// ⚠ **A stand-in when [`defects`](Item::defects) names `dcterms:created`**: the item's
    /// `dcterms:modified` in its place, which is the latest it can have been filed.
    pub created: u64,
    /// Milliseconds since the epoch.
    ///
    /// ⚠ **A stand-in when [`defects`](Item::defects) names `dcterms:modified`**: the
    /// item's `dcterms:created` in its place, which is the earliest it can have changed.
    pub modified: u64,
    /// Free tags.
    pub labels: Vec<String>,
    /// The resources this item is ABOUT.
    pub about: Vec<String>,
    /// Items this one blocks.
    pub blocks: Vec<String>,
    /// Items this one is part of.
    pub parents: Vec<String>,
    /// Items that are part of this one: every item carrying `ledger:parent` to it, whatever its
    /// status, sorted by IRI. The INBOUND side of [`parents`](Item::parents), so a goal shows
    /// its arcs without a query (ledger #1454). Added in 0.12.0.
    pub children: Vec<String>,
    /// See-also.
    pub related: Vec<String>,
    /// Items that introduced the defect reported here.
    pub caused_by: Vec<String>,
    /// Edges from items of OTHER ledgers into this one, as this ledger's mirror of them holds
    /// them: each subject's IRI and whether it is open, and nothing else (ledger #2829). Filled
    /// by the item's own read only, so a listing carries none. Added in 0.17.0.
    pub mirrored: Vec<Mirrored>,
    /// What the reader read AROUND to list this item — `unreadable dcterms:modified
    /// "yesterday"`, `missing dcterms:created` — in the words [`defects`] uses. Empty for
    /// every item written only through a ledger Sink.
    ///
    /// ★ **One malformed timestamp never drops an item** (ledger #866). Through 0.4.1 an
    /// out-of-band write of `dcterms:modified "yesterday"` took the item out of `items`
    /// (reported in a footer), out of `next` (silently — and with it every `blocks` edge it
    /// carried, so what it blocked was offered as ready), and out of the Turtle face. Now
    /// an unreadable or missing timestamp is treated as ABSENT and the other one stands in
    /// for it, and this list says so on every face. Only an item with NO readable
    /// timestamp is still unlistable, because no time it could be shown at is true.
    pub defects: Vec<String>,
    /// The NAMES of the lifecycle states the item holds (`queued`), sorted — empty means the
    /// state named `filed`. Through a ledger Sink there is at most one, because the state
    /// resource sets it by compare-and-set in one store update; two can only come from an
    /// out-of-band write, which the doctor reports. [`Item::state`] reads it.
    pub states: Vec<String>,
    /// The `ledger:state` values as stored, for the Turtle face and for comparing against a
    /// lifecycle's IRIs (a name alone would match another lifecycle's state of that name).
    pub(crate) state_values: Vec<sparql::Binding>,
    /// The unreadable timestamp values themselves, so the Turtle face can carry them
    /// as stored instead of asserting the stand-in as `dcterms:created`/`modified`.
    pub(crate) unread: Vec<(&'static str, sparql::Binding)>,
    /// Whether `created` / `modified` were read, rather than stood in for.
    pub(crate) read: (bool, bool),
}

/// One edge from an item of another ledger, as the mirror in this ledger's graph holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mirrored {
    /// `blocks` or `parent`.
    pub kind: String,
    /// The subject's IRI: the item in the other ledger.
    pub subject: String,
    /// Whether the subject is open.
    pub open: bool,
    /// Whether the reader holds the read grant of the subject's ledger, so the line can say
    /// where to read more.
    pub readable: bool,
}

impl Mirrored {
    /// `(open; in the ledger cli, not readable under your grants)`.
    fn note(&self) -> String {
        let ledger = crate::ledger::Ledger::of_subject(&self.subject)
            .map(|l| l.name().to_string())
            .unwrap_or_default();
        format!(
            "({}; in the ledger {ledger}{})",
            if self.open { "open" } else { "closed" },
            if self.readable {
                ""
            } else {
                ", not readable under your grants"
            }
        )
    }
}

impl Item {
    /// The one state this item is in: [`FILED`](crate::lifecycle::FILED) when it holds none,
    /// the state's name when it holds one, and `None` when it holds several — which no ledger
    /// write produces, and which the doctor reports.
    pub fn state(&self) -> Option<&str> {
        match self.states.as_slice() {
            [] => Some(crate::lifecycle::FILED),
            [one] => Some(one),
            _ => None,
        }
    }

    /// The `ledger:state` values exactly as stored — IRIs for every state a transition wrote.
    pub fn state_iris(&self) -> Vec<&str> {
        self.state_values.iter().map(|b| b.value.as_str()).collect()
    }

    /// The display number: `#12` in the default ledger, `acme#12` elsewhere.
    ///
    /// ★ Read from the item's own IRI rather than passed in, because the IRI is
    /// canonical: an item minted in `acme` carries `acme` in its name forever, so its
    /// display form cannot drift from the ledger it is actually in.
    pub fn short(&self) -> String {
        crate::ledger::Ledger::of_subject(&self.iri)
            .unwrap_or_default()
            .number(self.number)
    }

    /// One greppable line: number, status, priority, labels, title, holder.
    ///
    /// The shape is fixed on purpose — this is what "view ASAP" means in the REPL, and a
    /// line that changes shape per item cannot be read down a column or grepped.
    pub fn line(&self) -> String {
        let status = if self.open { "open  " } else { "closed" };
        let priority = match self.priority {
            Some(p) => format!("priority {p}"),
            None => "no priority set".to_string(),
        };
        let mut line = format!("{:>5}  {status}  {priority}  {}", self.short(), self.title);
        if !self.labels.is_empty() {
            line.push_str(&format!("  [{}]", self.labels.join(" ")));
        }
        if let Some(holder) = &self.claimed_by {
            line.push_str(&format!("  claimed:{holder}"));
        }
        if self.deferred {
            line.push_str("  deferred");
        }
        if let Some(awaiting) = &self.awaiting {
            line.push_str(&format!("  awaiting-{}", awaiting_name(awaiting)));
        }
        if let Some(reason) = &self.closed_reason {
            line.push_str(&format!("  ({reason})"));
        }
        line
    }

    /// The multi-line form: the line above, then the metadata a reader needs before
    /// touching the item, then the body.
    pub fn detail(&self) -> String {
        let mut out = self.line();
        out.push('\n');
        out.push_str(&format!("  iri:      {}\n", self.iri));
        // Only when there is one, so every item filed without a key renders exactly as it
        // did in 0.3.0 — the gonk bridges parse this face.
        if let Some(key) = &self.key {
            out.push_str(&format!("  key:      {key}\n"));
        }
        if let Some(kind) = &self.kind {
            out.push_str(&format!("  kind:     {kind}\n"));
        }
        out.push_str(&format!(
            "  filed:    {}{}{}\n",
            sparql::iso8601(self.created),
            claimed_date(self.created_claimed),
            self.author
                .as_ref()
                .map(|a| format!(" by {a}"))
                .unwrap_or_default()
        ));
        out.push_str(&format!(
            "  updated:  {}{}\n",
            sparql::iso8601(self.modified),
            claimed_date(self.modified_claimed)
        ));
        // Only when the store holds the date, so an open item, and a closed one without the
        // date, render as before (ledger #5285).
        if let Some(closed) = self.closed_at {
            out.push_str(&format!(
                "  closed:   {}{}\n",
                sparql::iso8601(closed),
                claimed_date(self.closed_at_claimed)
            ));
        }
        // Who, the git way (ledger #2827): the author verified or claimed, and the committer
        // the door stamped. Each only when there is one, so an item filed without either
        // renders as it did before.
        if let Some(author) = &self.author {
            out.push_str(&format!(
                "  author:   {author} ({})\n",
                crate::attribution::author_status(self.author_source.as_deref())
            ));
        }
        if let Some(committer) = &self.committer {
            out.push_str(&format!(
                "  committer: {committer}{}\n",
                self.committed_at
                    .map(|at| format!(" at {}", sparql::iso8601(at)))
                    .unwrap_or_default()
            ));
        }
        // Only when there is one, so an item written through the Sink renders exactly as
        // before. The sentence says which line above is a stand-in, not merely that one is.
        for defect in &self.defects {
            out.push_str(&format!("  ⚠ defect: {defect}\n"));
        }
        match self.read {
            (false, _) => out.push_str("  ⚠ `filed` above is dcterms:modified standing in\n"),
            (_, false) => out.push_str("  ⚠ `updated` above is dcterms:created standing in\n"),
            _ => {}
        }
        if let Some(revision) = &self.revision {
            out.push_str(&format!("  revision: {revision}\n"));
        }
        if let Some(raised) = &self.raised {
            out.push_str(&format!("  raised:   {raised}\n"));
        }
        for about in &self.about {
            out.push_str(&format!("  about:    {about}\n"));
        }
        for target in &self.blocks {
            out.push_str(&format!("  blocks:   {target}\n"));
        }
        for target in &self.parents {
            out.push_str(&format!("  parent:   {target}\n"));
        }
        // Only when there are some, like every edge above, so an item with none renders
        // exactly as in 0.11.
        for child in &self.children {
            out.push_str(&format!("  child:    {child}\n"));
        }
        for target in &self.caused_by {
            out.push_str(&format!("  caused by: {target}\n"));
        }
        for target in &self.related {
            out.push_str(&format!("  related:  {target}\n"));
        }
        // Only when there are some, so an item no other ledger links renders as before.
        for edge in &self.mirrored {
            let label = if edge.kind == "blocks" {
                "blocked-by:"
            } else {
                "child:   "
            };
            out.push_str(&format!("  {label} {} {}\n", edge.subject, edge.note()));
        }
        if let Some(purpose) = &self.purpose {
            out.push_str(&format!("  purpose:  {purpose}\n"));
        }
        // Only while claimed, so every item without a claim renders exactly as before.
        if let (Some(_), Some(epoch)) = (&self.claimed_by, self.claim_epoch) {
            out.push_str(&format!("  epoch:    {epoch}\n"));
        }
        // Each only when there is one, so every item without renders exactly as in 0.7.0.
        if let Some(principal) = &self.claim_principal {
            out.push_str(&format!("  principal: {principal}\n"));
        }
        if let Some(awaiting) = &self.awaiting {
            out.push_str(&format!("  awaiting: {}\n", awaiting_name(awaiting)));
        }
        // Only for a leased claim, so every claim taken without one renders as before.
        if let (Some(lease), Some(expires)) = (&self.lease, self.lease_expires) {
            out.push_str(&format!(
                "  lease:    {lease}, expires {}\n",
                sparql::iso8601(expires)
            ));
        }
        // Only when there is one, like `key:`, so an item that never entered a lifecycle
        // renders exactly as it did in 0.4.2.
        for state in &self.states {
            out.push_str(&format!("  state:    {state}\n"));
        }
        if !self.body.is_empty() {
            out.push('\n');
            for line in self.body.lines() {
                out.push_str(&format!("  {line}\n"));
            }
        }
        out
    }

    /// This item's triples, for the Turtle face.
    pub fn triples(&self, graph: &mut Graph) {
        let subject = match NamedNode::new(&self.iri) {
            Ok(node) => node,
            // Unreachable in practice (the IRI came out of the store), and a panic in a
            // read face would be the worst possible answer to a malformed row.
            Err(_) => return,
        };
        let mut push = |predicate: &str, object: oxrdf::Term| {
            if let Ok(p) = NamedNode::new(predicate) {
                graph.insert(&Triple::new(subject.clone(), p, object));
            }
        };
        push(v::ext::TYPE, named(v::ITEM_CLASS));
        if let Some(kind) = &self.kind {
            if let Ok(node) = NamedNode::new(kind) {
                push(v::ext::TYPE, node.into());
            }
        }
        push(
            v::NUMBER,
            typed(&self.number.to_string(), v::ext::XSD_INTEGER),
        );
        push(v::ext::TITLE, plain(&self.title));
        if let Some(digest) = &self.digest {
            push(v::DIGEST, plain(digest));
        }
        if let Some(digest) = &self.claim_digest {
            push(v::CLAIM_DIGEST, plain(digest));
        }
        if !self.body.is_empty() {
            push(v::BODY, plain(&self.body));
        }
        push(
            v::STATUS,
            named(if self.open { v::OPEN } else { v::CLOSED }),
        );
        if let Some(reason) = self.closed_reason.as_deref().and_then(v::close_reason) {
            push(v::CLOSED_REASON, named(reason));
        }
        if let Some(priority) = self.priority {
            push(
                v::PRIORITY,
                typed(&priority.to_string(), v::ext::XSD_INTEGER),
            );
        }
        if self.deferred {
            push(v::DEFERRED, typed("true", v::ext::XSD_BOOLEAN));
        }
        provenance(
            &mut push,
            &self.author,
            &self.author_source,
            &self.committer,
            self.committed_at,
        );
        if self.created_claimed {
            push(v::CREATED_SOURCE, plain(crate::attribution::IMPORT));
        }
        if self.modified_claimed {
            push(v::MODIFIED_SOURCE, plain(crate::attribution::IMPORT));
        }
        if let Some(revision) = &self.revision {
            push(v::REVISION, plain(revision));
        }
        if let Some(raised) = &self.raised {
            push(v::RAISED, typed(raised, v::ext::XSD_DATE));
        }
        if let Some(key) = &self.key {
            push(v::KEY, plain(key));
        }
        if let Some(holder) = &self.claimed_by {
            push(v::CLAIMED_BY, plain(holder));
        }
        if let Some(purpose) = &self.purpose {
            push(v::PURPOSE, plain(purpose));
        }
        if let Some(kind) = self
            .claim_kind
            .as_deref()
            .and_then(crate::claim::ClaimKind::from_word)
        {
            push(v::CLAIM_KIND, named(kind.iri()));
        }
        if let Some(lease) = &self.lease {
            push(v::LEASE, typed(lease, v::ext::XSD_DURATION));
        }
        if let Some(expires) = self.lease_expires {
            push(
                v::LEASE_EXPIRES,
                typed(&sparql::iso8601(expires), v::ext::XSD_DATETIME),
            );
        }
        // As stored, claimed or not: the epoch outlives the claim that set it.
        if let Some(epoch) = self.claim_epoch {
            push(
                v::CLAIM_EPOCH,
                typed(&epoch.to_string(), v::ext::XSD_INTEGER),
            );
        }
        for (predicate, value) in [
            (v::CLAIM_PRINCIPAL, &self.claim_principal),
            (v::AWAITING, &self.awaiting),
        ] {
            if let Some(node) = value.as_deref().and_then(|iri| NamedNode::new(iri).ok()) {
                push(predicate, node.into());
            }
        }
        // ⚠ A stand-in is never asserted: the graph face says what the store holds, so an
        // unreadable value goes out AS STORED and a missing one goes out as nothing.
        if self.read.0 {
            push(
                v::ext::CREATED,
                typed(&sparql::iso8601(self.created), v::ext::XSD_DATETIME),
            );
        }
        if self.read.1 {
            push(
                v::ext::MODIFIED,
                typed(&sparql::iso8601(self.modified), v::ext::XSD_DATETIME),
            );
        }
        for (predicate, value) in &self.unread {
            if let Some(term) = stored(value) {
                push(predicate, term);
            }
        }
        // As stored: a state is an IRI when a transition wrote it, and whatever an
        // out-of-band write left when one did not.
        for value in &self.state_values {
            if let Some(term) = stored(value) {
                push(v::STATE, term);
            }
        }
        for label in &self.labels {
            push(v::LABEL, plain(label));
        }
        for (predicate, values) in [
            (v::ABOUT, &self.about),
            (v::BLOCKS, &self.blocks),
            (v::PARENT, &self.parents),
            (v::RELATED, &self.related),
            (v::CAUSED_BY, &self.caused_by),
        ] {
            for value in values {
                if let Ok(node) = NamedNode::new(value) {
                    push(predicate, node.into());
                }
            }
        }
        // The children as the triples that make them so, `<child> ledger:parent <this>`: the
        // vocabulary has no inverse property, and minting one would put two spellings of one
        // fact in the graph. In a listing that holds the child too the triple is the same one,
        // and a graph holds it once.
        if let Ok(parent) = NamedNode::new(v::PARENT) {
            for child in &self.children {
                if let Ok(node) = NamedNode::new(child) {
                    graph.insert(&Triple::new(node, parent.clone(), subject.clone()));
                }
            }
        }
    }
}

/// The word for an `ledger:awaiting` value: `dispatcher` for
/// [`AWAITING_DISPATCHER`](crate::vocabulary::iri::AWAITING_DISPATCHER), the value as stored
/// for anything else (an out-of-band write).
pub fn awaiting_name(value: &str) -> &str {
    if value == v::iri::AWAITING_PERSON {
        return "person";
    }
    if value == v::iri::AWAITING_DISPATCHER {
        "dispatcher"
    } else {
        value
    }
}

/// One comment on an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    /// The stable IRI.
    pub iri: String,
    /// The item it is on.
    pub on_item: String,
    /// The text.
    pub body: String,
    /// Who wrote it.
    pub author: Option<String>,
    /// How [`author`](Comment::author) was admitted, as on an item (ledger #2827).
    pub author_source: Option<String>,
    /// The principal that wrote it (`ledger:committer`).
    pub committer: Option<String>,
    /// When the write landed (`ledger:committedAt`).
    pub committed_at: Option<u64>,
    /// Whether [`created`](Comment::created) is an authored date an importer claimed.
    pub created_claimed: bool,
    /// Milliseconds since the epoch.
    pub created: u64,
    /// The hand-backs this comment rejected (`ledger:rejects`, ledger #3071), sorted.
    pub rejects: Vec<String>,
    /// What makes it a dispatch note, when it is one (ledger #3718): who it is for and at
    /// which claim epoch, and the grant that admitted it, as the write recorded them.
    pub note: Option<Note>,
    /// What makes it a question, when it is one (ledger #5261).
    pub question: Option<Question>,
    /// The question this note answers (`ledger:answers`, ledger #5262), when it answers one.
    pub answers: Option<String>,
    /// The claimed decision facts, when the comment has the explicit decision type.
    pub decision: Option<Decision>,
    /// What makes it a checkpoint, when it is one (ledger #5456): the writer's account and the
    /// facts the ledger wrote beside it. `None` on every other comment.
    pub checkpoint: Option<Checkpoint>,
    /// The dispatch notes this comment acknowledges (`ledger:acks`, ledger #3718), sorted.
    pub acks: Vec<String>,
    /// Its place in its item's commit order (`ledger:itemRevision`, ledger #4199), allocated
    /// by the store in the update that wrote it. `None` on a comment written before that, whose
    /// place is approximate (created, then IRI, ahead of every comment with a revision), and on
    /// a write's own answer, rendered before the store allocates it. Per item: never compare
    /// two items' revisions.
    pub revision: Option<u64>,
}

/// A typed decision's asserted facts. Out-of-band records may lack either fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The claimed actor IRI, including a collective.
    pub decided_by: Option<NamedNode>,
    /// The claimed time, as a timezone-bearing xsd:dateTime lexical value.
    pub decided_at: Option<String>,
}

/// Parse a decision time without supplying missing precision or a timezone.
pub(crate) fn decision_time(value: &str) -> Option<oxsdatatypes::DateTime> {
    let time: oxsdatatypes::DateTime = value.parse().ok()?;
    time.timezone_offset()?;
    Some(time)
}

const DECISION_COLUMNS: &str = "?decision ?decidedBy ?decidedAt";

fn decision_optional(var: &str) -> String {
    // A malformed graph may assert several values. Omit the ambiguous fact and keep the comment.
    let fact = |predicate, binding| {
        format!(
            "OPTIONAL {{ {var} <{predicate}> {binding} . \
             FILTER NOT EXISTS {{ {var} <{predicate}> ?other . FILTER(!sameTerm({binding}, ?other)) }} }}"
        )
    };
    format!(
        "OPTIONAL {{ {var} <{}> <{}> . BIND(true AS ?decision) {} {} }}",
        v::ext::TYPE,
        v::DECISION_CLASS,
        fact(v::DECIDED_BY, "?decidedBy"),
        fact(v::DECIDED_AT, "?decidedAt")
    )
}

fn decision_of(row: &Row) -> Option<Decision> {
    row.get("decision")?;
    Some(Decision {
        decided_by: row
            .get("decidedBy")
            .filter(|b| b.kind == "uri")
            .and_then(|b| NamedNode::new(&b.value).ok()),
        decided_at: row
            .get("decidedAt")
            .filter(|b| b.datatype.as_deref() == Some(v::ext::XSD_DATETIME))
            .filter(|b| decision_time(&b.value).is_some())
            .map(|b| b.value.clone()),
    })
}

/// The facts a dispatch note carries beyond a comment's (ledger #3718), each read by the
/// write from the claim it was sent to, never from the caller's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// The holder label of the claim (`ledger:noteHolder`).
    pub holder: String,
    /// The claim's principal, when it had one (`ledger:noteTo` as an IRI).
    pub principal: Option<String>,
    /// The claim epoch it was sent at (`ledger:noteEpoch`).
    pub epoch: u64,
    /// The grant the write was admitted under (`ledger:noteGrant`).
    pub grant: String,
}

impl Note {
    /// `the dispatcher grant` for the close grant, `the write grant` for the write grant: the
    /// words the plain face says, never the IRI alone.
    pub fn grant_words(&self) -> &'static str {
        if self.grant.starts_with("urn:cap:ledger:write:") {
            "the write grant"
        } else {
            "the dispatcher grant"
        }
    }

    /// `note to worker-1 at epoch 2, sent under the dispatcher grant`.
    pub fn line(&self) -> String {
        format!(
            "note to {} at epoch {}, sent under {}",
            self.holder,
            self.epoch,
            self.grant_words()
        )
    }
}

/// The OPTIONALs that read a comment's dispatch-note facts and the notes it acknowledges
/// (ledger #3718), over the comment variable `var`.
pub(crate) fn note_optional(var: &str) -> String {
    format!(
        "OPTIONAL {{ {var} <{epoch}> ?noteEpoch ; <{holder}> ?noteHolder ; <{to}> ?noteTo ; \
         <{grant}> ?noteGrant }}\nOPTIONAL {{ {var} <{acks}> ?acks }}\n{question}",
        question = question_optional(var),
        epoch = v::NOTE_EPOCH,
        holder = v::NOTE_HOLDER,
        to = v::NOTE_TO,
        grant = v::NOTE_GRANT,
        acks = v::ACKS,
    )
}

/// The OPTIONAL that reads a comment's question facts (ledger #5261) over `var`, and whether
/// the question still waits ([`question_waiting`]).
pub(crate) fn question_optional(var: &str) -> String {
    format!(
        "OPTIONAL {{ {var} <{question}> true ; <{epoch}> ?questionEpoch ; <{on}> ?questionItem . \
         OPTIONAL {{ {var} <{holder}> ?questionHolder }} \
         OPTIONAL {{ {waiting} BIND(true AS ?questionWaiting) }} \
         OPTIONAL {{ {ended} BIND(true AS ?questionEnded) }} \
         OPTIONAL {{ ?answerNote <{answers}> {var} ; <{grant}> ?answerGrant ; \
         <{created}> ?answeredAt . OPTIONAL {{ ?answerNote <{committer}> ?answeredBy }} }} }}\n\
         OPTIONAL {{ {var} <{answers}> ?answers }}",
        waiting = question_waiting(var, "?questionItem"),
        ended = question_ended_unexplained(var, "?questionItem"),
        question = v::QUESTION,
        epoch = v::QUESTION_EPOCH,
        on = v::ON_ITEM,
        holder = v::QUESTION_HOLDER,
        answers = v::ANSWERS,
        grant = v::NOTE_GRANT,
        created = v::ext::CREATED,
        committer = v::COMMITTER,
    )
}

/// The pattern that holds while the question `question` on `item` (each a SPARQL variable or
/// `<iri>`) still waits (ledger #5261): its item awaits a person, is claimed, at the claim
/// epoch the question was asked at, no hand-back on the item came after it, and no note
/// answers it (ledger #5262). A hand-back
/// keeps the epoch, so without the last rule a question it withdrew would wait again once a
/// later question set `awaiting person` back. A wait left by an older host (a release or a
/// takeover at 0.28.1 keeps `awaiting person`) matches no question here.
pub(crate) fn question_waiting(question: &str, item: &str) -> String {
    format!(
        "{question} <{q}> true ; <{on}> {item} ; <{qepoch}> ?qwEpoch ; <{rev}> ?qwRevision . \
         {item} <{awaiting}> <{person}> ; <{claim_epoch}> ?qwEpoch ; <{by}> ?qwHolder . \
         FILTER NOT EXISTS {{ ?qwBack <{back}> true ; <{on}> {item} ; <{rev}> ?qwBackRevision . \
         FILTER(?qwBackRevision > ?qwRevision) }} \
         FILTER NOT EXISTS {{ ?qwAnswer <{answers}> {question} }}",
        answers = v::ANSWERS,
        q = v::QUESTION,
        on = v::ON_ITEM,
        qepoch = v::QUESTION_EPOCH,
        rev = v::ITEM_REVISION,
        awaiting = v::AWAITING,
        person = v::iri::AWAITING_PERSON,
        claim_epoch = v::CLAIM_EPOCH,
        by = v::CLAIMED_BY,
        back = v::HAND_BACK,
    )
}

/// The pattern that holds when the question `question` on `item` stopped waiting with nothing
/// on the ledger to say what ended it (ledger #5263): its item is open and still claimed at
/// the epoch the question was asked at, no longer awaits a person, no hand-back came after it
/// and no note answers it. This host never leaves that shape (a remark leaves a waiting
/// question standing); a host at 0.28.1 or older does, clearing the wait on any dispatcher
/// comment. So the question is said to have ended with no answer, never to have been
/// answered or withdrawn.
pub(crate) fn question_ended_unexplained(question: &str, item: &str) -> String {
    format!(
        "{question} <{qepoch}> ?qeEpoch ; <{rev}> ?qeRevision . \
         {item} <{status}> <{open}> ; <{claim_epoch}> ?qeEpoch ; <{by}> ?qeHolder . \
         FILTER NOT EXISTS {{ {item} <{awaiting}> <{person}> }} \
         FILTER NOT EXISTS {{ ?qeBack <{back}> true ; <{on}> {item} ; <{rev}> ?qeBackRevision . \
         FILTER(?qeBackRevision > ?qeRevision) }} \
         FILTER NOT EXISTS {{ ?qeAnswer <{answers}> {question} }}",
        qepoch = v::QUESTION_EPOCH,
        rev = v::ITEM_REVISION,
        status = v::STATUS,
        open = v::OPEN,
        claim_epoch = v::CLAIM_EPOCH,
        by = v::CLAIMED_BY,
        awaiting = v::AWAITING,
        person = v::iri::AWAITING_PERSON,
        back = v::HAND_BACK,
        on = v::ON_ITEM,
        answers = v::ANSWERS,
    )
}

/// ★ THE RULE for the grace after an answer (ledger #5301): the pattern binding `ends` (a
/// SPARQL variable) to when one answer's grace on `item` ends. The holder of a claim whose
/// question was answered has one full claim period to resume, counted from the answer: the
/// answer's own time (`dcterms:created` of the note that `ledger:answers` the question) plus
/// the claim's lease length (`ledger:lease`). Only a question of `item` asked at the claim's
/// CURRENT epoch counts, so a takeover's new claim gets no grace from the old one's answer;
/// a claim with no lease has no grace (it never runs out); a question withdrawn, or whose
/// wait ended with no answer, has no answer and so gives none. Never `ledger:awaitingAt`,
/// which other comments also write. With several answers, the item's grace is the latest.
///
/// A claim counts as run out at the later of `ledger:leaseExpires` and its grace, so a lease
/// that ends after the grace is not shortened. Nothing is stored: `next` ([`grace_ends`]),
/// the stalled view and the lapse sweep (`src/endpoints/lapse.rs`) and the doctor
/// (`src/doctor/lease_expired.rq`, `next_expiry.rq`, through `$IN_GRACE` and
/// `$GRACE_ENDS`) all read it from here.
///
/// `item` is a variable or `<iri>`, patterns anchored on it first.
pub(crate) fn answer_grace(item: &str, ends: &str) -> String {
    format!(
        "?graceQuestion <{on}> {item} ; <{q}> true ; <{qepoch}> ?graceEpoch . \
         {item} <{claim_epoch}> ?graceEpoch ; <{by}> ?graceHolder ; <{lease}> ?graceLease . \
         ?graceAnswer <{answers}> ?graceQuestion ; <{created}> ?graceAnswered . \
         BIND(?graceAnswered + ?graceLease AS {ends})",
        on = v::ON_ITEM,
        q = v::QUESTION,
        qepoch = v::QUESTION_EPOCH,
        claim_epoch = v::CLAIM_EPOCH,
        by = v::CLAIMED_BY,
        lease = v::LEASE,
        answers = v::ANSWERS,
        created = v::ext::CREATED,
    )
}

/// The pattern that holds while `item` is inside the grace after an answer at `now` (a SPARQL
/// term): [`answer_grace`] ends after it. Used as `MINUS { … }` beside a lease that ran out,
/// with `item` a variable both sides bind, it is the rule "run out at the later of the lease and the grace".
pub(crate) fn in_answer_grace(item: &str, now: &str) -> String {
    format!(
        "{} FILTER(?graceEnds > {now})",
        answer_grace(item, "?graceEnds")
    )
}

/// For each of `iris`, when its latest answer's grace ends ([`answer_grace`]): what `next`
/// reads for the claims whose lease has run out. An item with no grace is absent.
pub(crate) async fn grace_ends<S: AsRef<str>>(
    client: &StoreClient<'_, '_>,
    iris: impl IntoIterator<Item = S>,
) -> Result<BTreeMap<String, u64>> {
    let mut ends: BTreeMap<String, u64> = BTreeMap::new();
    for list in values_lists(iris)? {
        let query = format!(
            "SELECT ?item ?ends WHERE {{ {} }}",
            client.in_graph(&format!(
                "VALUES ?item {{ {list} }}\n{}",
                answer_grace("?item", "?ends")
            ))
        );
        for row in client.select(&query).await? {
            if let (Some(item), Some(end)) = (
                row.get("item"),
                row.get("ends").and_then(|b| millis(&b.value)),
            ) {
                let entry = ends.entry(item.value.clone()).or_insert(end);
                *entry = (*entry).max(end);
            }
        }
    }
    Ok(ends)
}

/// An item's questions and hand-backs, and its `awaitingAt` stamp, read before a write that
/// tests whether a question waits (ledger #5262).
///
/// # ★ Why they are read first and listed
///
/// The store's narrow write door copies the quads each triple pattern can match by its own
/// constants (`ikigai_store::confine`) and refuses past the host's bound (250,000 quads by
/// default). [`question_waiting`] with a variable question, or its hand-back clause, has
/// patterns like `?question ledger:itemRevision ?r` whose only constant is a predicate every
/// item and comment carries, so each copied the ledger's whole revision history. A write lists
/// the item's questions and hand-backs here, in a `VALUES` block in the same group as each such
/// pattern ([`question_waiting_in`]), and the copy is the item's own (see
/// `src/endpoints/counts.rs`, which explains the rule for status events).
///
/// # ★ And the write holds only while the lists are whole
///
/// A question or a hand-back written after this read would be missing from the lists. Each
/// writes the item's `awaitingAt` (an ask sets `awaiting person`, a hand-back `awaiting
/// dispatcher`, a clear ends either), so [`WaitLists::unchanged`] is the guard: the stamp is
/// still the one read. It is anchored on the item, so it copies one quad.
#[derive(Debug, Clone, Default)]
pub(crate) struct WaitLists {
    item: String,
    questions: Vec<String>,
    handbacks: Vec<String>,
    awaiting_at: Option<String>,
}

impl WaitLists {
    /// Read `item`'s lists.
    pub(crate) async fn read(client: &StoreClient<'_, '_>, item: &str) -> Result<WaitLists> {
        let query = format!(
            "SELECT ?kind ?c ?at WHERE {{ {} }}",
            client.in_graph(&format!(
                "{{ ?c <{on}> <{item}> ; <{q}> true . BIND(\"q\" AS ?kind) }} UNION \
                 {{ ?c <{on}> <{item}> ; <{back}> true . BIND(\"h\" AS ?kind) }} UNION \
                 {{ <{item}> <{at}> ?at . BIND(\"a\" AS ?kind) }}",
                on = v::ON_ITEM,
                q = v::QUESTION,
                back = v::HAND_BACK,
                at = v::AWAITING_AT,
            ))
        );
        let mut lists = WaitLists {
            item: item.to_string(),
            ..WaitLists::default()
        };
        for row in client.select(&query).await? {
            let value = |name: &str| row.get(name).map(|b| b.value.clone());
            match row.get("kind").map(|b| b.value.as_str()) {
                Some("q") => lists.questions.extend(value("c")),
                Some("h") => lists.handbacks.extend(value("c")),
                Some("a") => lists.awaiting_at = value("at"),
                _ => {}
            }
        }
        lists.questions.sort();
        lists.questions.dedup();
        lists.handbacks.sort();
        lists.handbacks.dedup();
        Ok(lists)
    }

    /// The guard every operation that uses these lists carries: the item's `awaitingAt` is
    /// still the one read, so no question or hand-back was written since.
    pub(crate) fn unchanged(&self) -> String {
        match &self.awaiting_at {
            Some(at) => format!(
                "<{item}> <{p}> ?listedAt . FILTER(STR(?listedAt) = {})",
                literal(at),
                item = self.item,
                p = v::AWAITING_AT
            ),
            None => format!(
                "FILTER NOT EXISTS {{ <{item}> <{p}> ?listedAt }}",
                item = self.item,
                p = v::AWAITING_AT
            ),
        }
    }

    fn values(var: &str, iris: &[String]) -> String {
        let iris: Vec<String> = iris.iter().map(|iri| format!("<{iri}>")).collect();
        format!("VALUES {var} {{ {} }}", iris.join(" "))
    }
}

/// [`question_waiting`] for a write (ledger #5262): every pattern with a variable subject is
/// narrowed by a `VALUES` block in its own group listing what `lists` read, so the store copies
/// the item's own questions and hand-backs and nothing else. Carry [`WaitLists::unchanged`]
/// beside it.
pub(crate) fn question_waiting_in(question: &str, item: &str, lists: &WaitLists) -> String {
    let listed = if question.starts_with('?') {
        WaitLists::values(question, &lists.questions)
    } else {
        String::new()
    };
    format!(
        "{listed} {question} <{q}> true ; <{on}> {item} ; <{qepoch}> ?qwEpoch ; <{rev}> ?qwRevision . \
         {item} <{awaiting}> <{person}> ; <{claim_epoch}> ?qwEpoch ; <{by}> ?qwHolder . \
         FILTER NOT EXISTS {{ {backs} ?qwBack <{back}> true ; <{on}> {item} ; <{rev}> ?qwBackRevision . \
         FILTER(?qwBackRevision > ?qwRevision) }} \
         FILTER NOT EXISTS {{ {listed} ?qwAnswer <{answers}> {question} }}",
        backs = WaitLists::values("?qwBack", &lists.handbacks),
        answers = v::ANSWERS,
        q = v::QUESTION,
        on = v::ON_ITEM,
        qepoch = v::QUESTION_EPOCH,
        rev = v::ITEM_REVISION,
        awaiting = v::AWAITING,
        person = v::iri::AWAITING_PERSON,
        claim_epoch = v::CLAIM_EPOCH,
        by = v::CLAIMED_BY,
        back = v::HAND_BACK,
    )
}

/// The question facts in a row [`question_optional`] read, when the comment is a question.
pub(crate) fn question_of(row: &sparql::Row) -> Option<Question> {
    let answer = row.get("answerNote").map(|note| Answer {
        note: note.value.clone(),
        by: row.get("answeredBy").map(|b| b.value.clone()),
        at: row
            .get("answeredAt")
            .and_then(|at| millis(&at.value))
            .unwrap_or(0),
        grant: row
            .get("answerGrant")
            .map(|b| b.value.clone())
            .unwrap_or_default(),
    });
    Some(Question {
        epoch: row.get("questionEpoch")?.value.parse().ok()?,
        holder: row.get("questionHolder").map(|b| b.value.clone()),
        state: if answer.is_some() {
            QuestionState::Answered
        } else if row.contains_key("questionWaiting") {
            QuestionState::Waiting
        } else if row.contains_key("questionEnded") {
            QuestionState::Ended
        } else {
            QuestionState::Withdrawn
        },
        answer,
    })
}

/// The question a note answers (`ledger:answers`, ledger #5262), in a row
/// [`question_optional`] read.
pub(crate) fn answers_of(row: &sparql::Row) -> Option<String> {
    row.get("answers").map(|b| b.value.clone())
}

/// What makes a comment a question (ledger #5261): the claim that asked it, as the write
/// recorded it, and whether it still waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// The claim epoch it was asked at.
    pub epoch: u64,
    /// The holder label of the claim that asked it.
    pub holder: Option<String>,
    /// Whether it still waits.
    pub state: QuestionState,
    /// The note that answered it, when one did (ledger #5262).
    pub answer: Option<Answer>,
}

/// The note that answered a question (ledger #5262): who sent it, when, and under which
/// grant, as the note's own write recorded them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The note's IRI.
    pub note: String,
    /// The verified principal that sent it (its committer).
    pub by: Option<String>,
    /// When it was written, in milliseconds since the epoch.
    pub at: u64,
    /// The grant the note was admitted under (`ledger:noteGrant`).
    pub grant: String,
}

impl Answer {
    /// `the dispatcher grant` or `the write grant`, as a note's line says it.
    pub fn grant_words(&self) -> &'static str {
        if self.grant.starts_with("urn:cap:ledger:write:") {
            "the write grant"
        } else {
            "the dispatcher grant"
        }
    }

    /// `answered by urn:… at 2026-12-27T10:00:00.000Z under the dispatcher grant`.
    pub fn words(&self) -> String {
        format!(
            "answered by {} at {} under {}",
            self.by.as_deref().unwrap_or("an unrecorded principal"),
            sparql::iso8601(self.at),
            self.grant_words()
        )
    }
}

/// Where a question stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum QuestionState {
    /// Its item awaits a person under the epoch it was asked at.
    Waiting,
    /// Answered by a note (`note answers=`, ledger #5262).
    Answered,
    /// Ended without an answer: a hand-back, release, takeover, close or reopen.
    Withdrawn,
    /// No longer waiting, with no answer and nothing on the ledger that says what ended it:
    /// the shape a host at 0.28.1 or older leaves when a dispatcher's comment cleared the
    /// wait (ledger #5263). Added after 0.28.1.
    Ended,
}

impl QuestionState {
    /// The JSON word: `waiting`, `answered`, `withdrawn` or `ended` (after 0.28.1).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Answered => "answered",
            Self::Withdrawn => "withdrawn",
            Self::Ended => "ended",
        }
    }
}

impl Question {
    /// `question from worker-1 at epoch 3, waiting for an answer`.
    pub fn line(&self) -> String {
        let state = match (self.state, &self.answer) {
            (QuestionState::Waiting, _) => "waiting for an answer".to_string(),
            (QuestionState::Answered, Some(answer)) => answer.words(),
            (QuestionState::Answered, None) => "answered".to_string(),
            (QuestionState::Withdrawn, _) => {
                "withdrawn, no longer waiting for an answer".to_string()
            }
            (QuestionState::Ended, _) => "no longer waiting: the wait ended with no answer, \
                 and nothing on the ledger says what ended it"
                .to_string(),
        };
        format!(
            "question from {} at epoch {}, {state}",
            self.holder.as_deref().unwrap_or("the holder"),
            self.epoch
        )
    }
}

/// The dispatch-note facts in a row [`note_optional`] read, when the comment is a note.
pub(crate) fn note_of(row: &sparql::Row) -> Option<Note> {
    let to = row.get("noteTo")?;
    Some(Note {
        holder: row.get("noteHolder")?.value.clone(),
        principal: (to.kind == "uri").then(|| to.value.clone()),
        epoch: row.get("noteEpoch")?.value.parse().ok()?,
        grant: row.get("noteGrant")?.value.clone(),
    })
}

/// The note a row [`note_optional`] read says the comment acknowledges, if any.
pub(crate) fn acks_of(row: &sparql::Row) -> Vec<String> {
    row.get("acks")
        .map(|b| b.value.clone())
        .into_iter()
        .collect()
}

impl Comment {
    /// One block of text, stamped and attributed.
    pub fn render(&self) -> String {
        let author = match &self.author {
            Some(author) => format!(
                "{author} ({})",
                crate::attribution::author_status(self.author_source.as_deref())
            ),
            None => "(unattributed)".to_string(),
        };
        // The committer only when it is not the author: a verified author IS the committer.
        let committer = match &self.committer {
            Some(c) if self.author.as_deref() != Some(c) => format!(", committed by {c}"),
            _ => String::new(),
        };
        // At the header's indent, less than the text's, so no comment's words can pass for it.
        let rejects: String = self
            .rejects
            .iter()
            .map(|handback| format!("  rejects: {handback}\n"))
            .collect();
        // A note says so in words, at the header's indent (ledger #3718), and so does an
        // acknowledgment: no sign alone marks either.
        let note = self
            .note
            .as_ref()
            .map(|note| format!("    {}\n", note.line()))
            .unwrap_or_default();
        let question = self
            .question
            .as_ref()
            .map(|question| format!("    {}\n", question.line()))
            .unwrap_or_default();
        // An answer names its question at the header's indent (ledger #5262), as a rejection
        // names its hand-back.
        let answers = self
            .answers
            .as_ref()
            .map(|question| format!("  answers question: {question}\n"))
            .unwrap_or_default();
        let note = format!("{answers}{note}{question}");
        let acks: String = self
            .acks
            .iter()
            .map(|acked| format!("  acknowledges note: {acked}\n"))
            .collect();
        let mut decision = String::new();
        if let Some(facts) = &self.decision {
            if let Some(maker) = &facts.decided_by {
                decision.push_str(&format!("  decision maker: {} (claimed)\n", maker.as_str()));
            }
            if let Some(time) = &facts.decided_at {
                decision.push_str(&format!("  decision time: {time} (claimed)\n"));
            }
        }
        let rejects = format!("{rejects}{acks}");
        // ★ A checkpoint (ledger #5456) is a labeled block: the latest in full, an earlier one
        // as one line. Every value in it is the writer's, escaped onto its line.
        if let Some(cp) = &self.checkpoint {
            let when = format!(
                "{}{}",
                sparql::iso8601(self.created),
                claimed_date(self.created_claimed)
            );
            if let Some(later) = cp.superseded_at {
                return format!(
                    "  checkpoint by {author}{committer} at {when}: {} at epoch {}, superseded \
                     by the checkpoint at epoch {later} (the JSON face has it in full)\n",
                    quoted_line(&cp.holder),
                    cp.epoch
                );
            }
            return format!(
                "  checkpoint by {author}{committer} at {when}:\n{}    status: {}\n{}",
                // The ledger's lines first, then the status, then the rest of the account.
                cp.plain_head("    "),
                quoted_line(&self.body),
                cp.plain_body("    ")
            );
        }
        format!(
            "  comment by {author}{committer} at {}{}:\n{rejects}{note}{decision}{}\n",
            sparql::iso8601(self.created),
            claimed_date(self.created_claimed),
            self.body
                .lines()
                .map(|l| format!("    {l}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    }

    /// This comment's triples, for the Turtle face.
    pub fn triples(&self, graph: &mut Graph) {
        let (Ok(subject), Ok(item)) = (NamedNode::new(&self.iri), NamedNode::new(&self.on_item))
        else {
            return;
        };
        let mut push = |predicate: &str, object: oxrdf::Term| {
            if let Ok(p) = NamedNode::new(predicate) {
                graph.insert(&Triple::new(subject.clone(), p, object));
            }
        };
        push(v::ext::TYPE, named(v::COMMENT_CLASS));
        push(v::ON_ITEM, item.clone().into());
        push(v::BODY, plain(&self.body));
        provenance(
            &mut push,
            &self.author,
            &self.author_source,
            &self.committer,
            self.committed_at,
        );
        if self.created_claimed {
            push(v::CREATED_SOURCE, plain(crate::attribution::IMPORT));
        }
        push(
            v::ext::CREATED,
            typed(&sparql::iso8601(self.created), v::ext::XSD_DATETIME),
        );
        for handback in &self.rejects {
            if let Ok(handback) = NamedNode::new(handback) {
                push(v::REJECTS, handback.into());
            }
        }
        if let Some(note) = &self.note {
            push(v::ext::TYPE, named(v::DISPATCH_NOTE_CLASS));
            push(v::NOTE_HOLDER, plain(&note.holder));
            match note
                .principal
                .as_deref()
                .and_then(|p| NamedNode::new(p).ok())
            {
                Some(principal) => push(v::NOTE_TO, principal.into()),
                None => push(v::NOTE_TO, plain(&note.holder)),
            }
            push(
                v::NOTE_EPOCH,
                typed(&note.epoch.to_string(), v::ext::XSD_INTEGER),
            );
            if let Ok(grant) = NamedNode::new(&note.grant) {
                push(v::NOTE_GRANT, grant.into());
            }
        }
        if let Some(question) = &self.question {
            push(v::QUESTION, typed("true", v::ext::XSD_BOOLEAN));
            push(
                v::QUESTION_EPOCH,
                typed(&question.epoch.to_string(), v::ext::XSD_INTEGER),
            );
            if let Some(holder) = &question.holder {
                push(v::QUESTION_HOLDER, plain(holder));
            }
        }
        if let Some(question) = &self.answers {
            push(v::ANSWERS, named(question));
        }
        if let Some(facts) = &self.decision {
            push(v::ext::TYPE, named(v::DECISION_CLASS));
            if let Some(maker) = &facts.decided_by {
                push(v::DECIDED_BY, maker.clone().into());
            }
            if let Some(time) = &facts.decided_at {
                push(v::DECIDED_AT, typed(time, v::ext::XSD_DATETIME));
            }
        }
        for acked in &self.acks {
            if let Ok(acked) = NamedNode::new(acked) {
                push(v::ACKS, acked.into());
            }
        }
        if let Some(cp) = &self.checkpoint {
            cp.triples(&subject, &item, graph);
        }
    }
}

/// ` (claimed)` after a date an import principal claimed, and nothing after the kernel's.
fn claimed_date(claimed: bool) -> &'static str {
    if claimed {
        " (claimed)"
    } else {
        ""
    }
}

/// The author, its source, the committer and the commit time as the Turtle face writes
/// them: an author with a source is a principal's IRI, and one without is free text.
fn provenance(
    push: &mut impl FnMut(&str, oxrdf::Term),
    author: &Option<String>,
    source: &Option<String>,
    committer: &Option<String>,
    committed_at: Option<u64>,
) {
    if let Some(author) = author {
        match (source, NamedNode::new(author)) {
            (Some(source), Ok(node)) => {
                push(v::AUTHOR, node.into());
                push(v::AUTHOR_SOURCE, plain(source));
            }
            _ => push(v::AUTHOR, plain(author)),
        }
    }
    if let Some(node) = committer.as_deref().and_then(|c| NamedNode::new(c).ok()) {
        push(v::COMMITTER, node.into());
    }
    if let Some(at) = committed_at {
        push(
            v::COMMITTED_AT,
            typed(&sparql::iso8601(at), v::ext::XSD_DATETIME),
        );
    }
}

/// A `NamedNode` term.
pub(crate) fn named(iri: &str) -> oxrdf::Term {
    NamedNode::new(iri).expect("a constant IRI").into()
}

/// A plain string literal term.
pub(crate) fn plain(text: &str) -> oxrdf::Term {
    Literal::new_simple_literal(text).into()
}

/// A value read out of the store, as the store holds it — for a value this crate cannot
/// parse and so must not restate. A blank node is `None`: its label is scoped to the result
/// set it came in, so restating it would name a different node.
fn stored(value: &sparql::Binding) -> Option<oxrdf::Term> {
    match value.kind.as_str() {
        "uri" => NamedNode::new(&value.value).ok().map(Into::into),
        "bnode" => None,
        _ => match (&value.lang, &value.datatype) {
            (Some(tag), _) => Literal::new_language_tagged_literal(&value.value, tag)
                .ok()
                .map(Into::into),
            (None, Some(datatype)) => NamedNode::new(datatype)
                .ok()
                .map(|d| Literal::new_typed_literal(&value.value, d).into()),
            (None, None) => Some(plain(&value.value)),
        },
    }
}

/// A typed literal term.
pub(crate) fn typed(lexical: &str, datatype: &str) -> oxrdf::Term {
    Literal::new_typed_literal(lexical, NamedNode::new(datatype).expect("a constant IRI")).into()
}

/// Serialize a graph as Turtle with this module's prefixes.
///
/// ⚠ Serialized, never formatted by hand. A title carrying a quote, a newline or a
/// backslash is ordinary ledger content, and the one thing here that is not guessing
/// about how to write it is `oxrdfio`.
pub fn turtle(graph: &Graph) -> Result<Vec<u8>> {
    let mut serializer = oxrdfio::RdfSerializer::from_format(oxrdfio::RdfFormat::Turtle);
    for (prefix, iri) in [
        ("ledger", v::LEDGER_NS),
        ("dcterms", "http://purl.org/dc/terms/"),
        ("prov", "http://www.w3.org/ns/prov#"),
        ("sig", v::ext::SIGN_NS),
    ] {
        serializer = serializer
            .with_prefix(prefix, iri)
            .map_err(|e| Error::Endpoint(format!("prefix {prefix}: {e}")))?;
    }
    let mut writer = serializer.for_writer(Vec::new());
    // Sorted, so the same graph serializes to the same bytes — which is what makes a
    // cached representation a byte-identical cache hit rather than a coin flip.
    let mut triples: Vec<_> = graph.iter().map(|t| t.into_owned()).collect();
    triples.sort_by_key(|t| format!("{} {} {}", t.subject, t.predicate, t.object));
    for triple in &triples {
        writer
            .serialize_triple(triple)
            .map_err(|e| Error::Endpoint(format!("serializing Turtle: {e}")))?;
    }
    writer
        .finish()
        .map_err(|e| Error::Endpoint(format!("serializing Turtle: {e}")))
}

// ------------------------------------------------------------------ reading the store

/// Require a time zone on a listing date boundary.
pub(crate) fn validate_since(name: &str, value: &str) -> Result<()> {
    if decision_time(value).is_none() {
        return Err(Error::InvalidArgument {
            name: name.to_string(),
            detail: "supply an xsd:dateTime with a time zone (Z or +hh:mm), such as 2026-11-01T18:30:00Z".to_string(),
        });
    }
    Ok(())
}

/// The lexical form of a REAL calendar date, `YYYY-MM-DD` (ledger #4916): month 01 to 12, a day
/// that month has, and 29 February only in a leap year (divisible by 4, and not by 100 unless by
/// 400). A stored `"2026-02-30"^^xsd:date` or `"2026-13-01"` is uncheckable, never due: the
/// store keeps an ill-formed literal as written, so its datatype alone does not say it is valid.
const REVISIT_CALENDAR_DATE: &str = "^([0-9]{4}-((0[13578]|1[02])-(0[1-9]|[12][0-9]|3[01])|(0[469]|11)-(0[1-9]|[12][0-9]|30)|02-(0[1-9]|1[0-9]|2[0-8]))|([0-9]{2}([02468][48]|[13579][26]|[2468]0)|([02468][048]|[13579][26])00)-02-29)$";

/// The WHERE-clause fragment a [`Filter`] becomes.
///
/// # ⚠ Why these values are still built as terms and not passed as `bindings=`
///
/// `urn:iki:store:graph-select` takes a `bindings=` argument where a value never reaches
/// the SPARQL parser at all — strictly stronger than building a term, and the right default
/// for a query. This function does not use it, and the reason is one clause:
///
/// **`FILTER NOT EXISTS` is unreachable by binding.** Measured against `ikigai-store` 0.2.2
/// on 2026-09-13: a variable occurring only inside `FILTER NOT EXISTS { … }` is not in the
/// projection *even under `SELECT *`*, and the endpoint **refuses** the binding rather than
/// ignoring it. The refusal is the right behavior — a filter you thought was applied can
/// never silently not be — but it means the `without` filter here (`FILTER NOT EXISTS
/// { ?item ledger:label "x" }`) cannot take that door at all.
///
/// So adopting it would bind `kind`, `about`, `parent` and `holder` and interpolate
/// `without` and all but the first of `labels` (a `VALUES` list inside a `NOT EXISTS` since
/// 0.12.0), leaving **two mechanisms in one query string** — and a reader could no longer
/// tell which path a value took by looking at it. One mechanism used everywhere is worth
/// more here than a stronger one used in most places, because the value of the strong door
/// is that you never have to check. Every value below becomes an RDF term through
/// `ikigai_store::sparql`, which is the crate that owns the grammar, and the hostile-content
/// test in `crate::sparql` pins the composition.
///
/// What would change the answer: a way to bind into a `NOT EXISTS` subpattern (upstream, in
/// oxigraph), or dropping `without` in favor of a shape this crate writes differently —
/// `MINUS`, which has the same scoping problem, or a client-side exclusion, which moves work
/// out of the store for no gain.
fn filter_clauses(filter: &Filter) -> Result<String> {
    let mut clauses = String::new();
    for (name, predicate, value) in [
        ("modified_since", v::ext::MODIFIED, &filter.modified_since),
        ("created_since", v::ext::CREATED, &filter.created_since),
    ] {
        if let Some(value) = value {
            validate_since(name, value)?;
            clauses.push_str(&format!(
                "FILTER EXISTS {{ ?item <{predicate}> ?sinceValue . FILTER(<{}>(?sinceValue) >= <{}>({})) }}\n",
                v::ext::XSD_DATETIME, v::ext::XSD_DATETIME, literal(value)
            ));
        }
    }
    if let Some(kind) = &filter.kind {
        clauses.push_str(&format!(
            "?item <{}> {} .\n",
            v::ext::TYPE,
            sparql::iri(kind, "kind")?
        ));
    }
    match filter.status {
        Status::Open => clauses.push_str(&format!("?item <{}> <{}> .\n", v::STATUS, v::OPEN)),
        Status::Closed => clauses.push_str(&format!("?item <{}> <{}> .\n", v::STATUS, v::CLOSED)),
        Status::All => {}
    }
    // ★ **Two clauses for every wanted label, whatever their number** (ledger #1452). Through
    // 0.11.1 each label was a triple pattern here, so each widened the main join by one, and
    // the store refuses a join wider than 32 operands (`MAX_JOIN_OPERANDS`) before planning:
    // `items` refused at 28 labels and `next` at 30, with an error about SPARQL patterns that
    // never named `labels=`. Now the FIRST label stays a pattern, so the store still starts
    // from its label index (all of them in the list instead measured 2.3× slower on a count
    // over 5,000 items), and the rest are one double negation, "no other wanted label is
    // missing": a `VALUES` list, which costs one operand of its OWN join and no algebra nodes
    // per value, inside a `FILTER NOT EXISTS`, which adds nothing to the join it sits in. So
    // `labels=` widens the main join by one at any length. Not a
    // `GROUP BY … HAVING (COUNT(…) = n)`: a label named twice would need deduplicating first or
    // it could never match, and a double negation has no count to get wrong.
    if let Some((first, rest)) = filter.labels.split_first() {
        clauses.push_str(&format!("?item <{}> {} .\n", v::LABEL, literal(first)));
        if !rest.is_empty() {
            let wanted = rest
                .iter()
                .map(|label| literal(label))
                .collect::<Vec<_>>()
                .join(" ");
            clauses.push_str(&format!(
                "FILTER NOT EXISTS {{ VALUES ?wantedLabel {{ {wanted} }}\n  \
                 FILTER NOT EXISTS {{ ?item <{}> ?wantedLabel }} }}\n",
                v::LABEL
            ));
        }
    }
    for label in &filter.without {
        clauses.push_str(&format!(
            "FILTER NOT EXISTS {{ ?item <{}> {} }}\n",
            v::LABEL,
            literal(label)
        ));
    }
    for (name, priorities, exclude) in [
        ("priority", &filter.priority, false),
        ("without_priority", &filter.without_priority, true),
    ] {
        if priorities.is_empty() {
            continue;
        }
        let mut alternatives = Vec::new();
        let mut levels = Vec::new();
        for priority in priorities {
            match priority {
                None => alternatives.push(format!(
                    "NOT EXISTS {{ ?item <{}> ?anyPriority }}",
                    v::PRIORITY
                )),
                Some(level @ 0..=4) => levels.push(sparql::integer(i64::from(*level))),
                Some(level) => {
                    return Err(Error::InvalidArgument {
                        name: name.to_string(),
                        detail: format!(
                            "`{level}` is not one of 0, 1, 2, 3, 4, none (no priority set)"
                        ),
                    });
                }
            }
        }
        if !levels.is_empty() {
            alternatives.push(format!(
                "EXISTS {{ ?item <{}> ?matchedPriority . FILTER(?matchedPriority IN ({})) }}",
                v::PRIORITY,
                levels.join(", ")
            ));
        }
        let expression = alternatives.join(" || ");
        if exclude {
            clauses.push_str(&format!("FILTER(!({expression}))\n"));
        } else {
            clauses.push_str(&format!("FILTER({expression})\n"));
        }
    }
    if let Some(about) = &filter.about {
        clauses.push_str(&format!(
            "?item <{}> {} .\n",
            v::ABOUT,
            sparql::iri(about, "about")?
        ));
    }
    if let Some(key) = &filter.key {
        clauses.push_str(&format!("?item <{}> {} .\n", v::KEY, literal(key)));
    }
    if let Some(parent) = &filter.parent {
        clauses.push_str(&format!(
            "?item <{}> {} .\n",
            v::PARENT,
            sparql::iri(parent, "parent")?
        ));
    }
    match &filter.holder {
        Holder::Any => {}
        Holder::None => clauses.push_str(&format!(
            "FILTER NOT EXISTS {{ ?item <{}> ?anyHolder }}\n",
            v::CLAIMED_BY
        )),
        Holder::Named(name) => {
            clauses.push_str(&format!("?item <{}> {} .\n", v::CLAIMED_BY, literal(name)))
        }
    }
    if let Some(whom) = &filter.awaiting {
        clauses.push_str(&format!(
            "?item <{}> {} .\n",
            v::AWAITING,
            sparql::iri(whom, "awaiting")?
        ));
    }
    match filter.deferred {
        Deferred::Include => {}
        Deferred::Exclude => clauses.push_str(&format!(
            "FILTER NOT EXISTS {{ ?item <{}> true }}\n",
            v::DEFERRED
        )),
        Deferred::Only => clauses.push_str(&format!("?item <{}> true .\n", v::DEFERRED)),
        Deferred::Due => {
            // Exactly one value, a real calendar date typed xsd:date, on or before the caller's date. The
            // lexical forms compare as strings (see `ledger:raised` on why not as dates).
            let as_of = filter.as_of.as_deref().unwrap_or_default();
            clauses.push_str(&format!(
                "?item <{deferred}> true . ?item <{by}> ?revisitDue .\n\
                 FILTER(DATATYPE(?revisitDue) = <{date}> && REGEX(STR(?revisitDue), \"{REVISIT_CALENDAR_DATE}\") && STR(?revisitDue) <= {as_of})\n\
                 FILTER NOT EXISTS {{ ?item <{by}> ?revisitOther . FILTER(?revisitOther != ?revisitDue) }}\n",
                deferred = v::DEFERRED,
                by = v::REVISIT_BY,
                date = v::ext::XSD_DATE,
                as_of = literal(as_of),
            ));
        }
        Deferred::Undated => clauses.push_str(&format!(
            "?item <{}> true .\nFILTER NOT EXISTS {{ ?item <{}> ?revisitAny }}\n",
            v::DEFERRED,
            v::REVISIT_BY
        )),
        // Uncheckable is either half (ledger #4935): a date that is not exactly one valid date,
        // or a revisit condition the endpoint could not check, listed in `revisit_items`. One
        // FILTER on `?item`, so an item both halves name is one row, not two.
        Deferred::Uncheckable => clauses.push_str(&format!(
            "?item <{deferred}> true .\n\
             FILTER(EXISTS {{ ?item <{by}> ?revisitBad . \
             FILTER(EXISTS {{ ?item <{by}> ?revisitOther . FILTER(?revisitOther != ?revisitBad) }} \
             || DATATYPE(?revisitBad) != <{date}> \
             || !REGEX(STR(?revisitBad), \"{REVISIT_CALENDAR_DATE}\")) }} \
             || ?item IN ({listed}))\n",
            deferred = v::DEFERRED,
            by = v::REVISIT_BY,
            date = v::ext::XSD_DATE,
            listed = filter
                .revisit_items
                .as_deref()
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(", "),
        )),
        // The items whose revisit condition the endpoint found met (ledger #4935): the
        // condition is evaluated on read, item by item, never in this query.
        Deferred::Triggered => clauses.push_str(&format!(
            "?item <{}> true .\nVALUES ?item {{ {} }}\n",
            v::DEFERRED,
            filter.revisit_items.as_deref().unwrap_or_default()
        )),
    }
    if filter.is_title_text() {
        if let Some(text) = &filter.text {
            clauses.push_str(&format!(
                "FILTER(CONTAINS(LCASE(STR(?title)), LCASE({})))\n",
                literal(text)
            ));
        }
    } else {
        // The first group is the lead ([`search_lead`]); every other one is checked against
        // the items it admitted, each with the item already bound.
        for (n, group) in filter
            .groups()
            .iter()
            .enumerate()
            .skip(usize::from(filter.search.phrase.is_none()))
        {
            clauses.push_str(&format!(
                "FILTER EXISTS {{ {} }}\n",
                search_branches(filter.search.fields, n, false, None, |hay| {
                    terms_test(hay, group, filter.search.whole_word)
                })
            ));
        }
    }
    Ok(clauses)
}

/// `pattern`, the items a listing reads, with `filter`'s clauses: the text search's lead
/// FIRST ([`search_lead`]), then the pattern, then the rest of the filter.
fn filtered(filter: &Filter, pattern: &str) -> Result<String> {
    Ok(format!(
        "{}{pattern}{}",
        search_lead(filter),
        filter_clauses(filter)?
    ))
}

/// The items whose fields match the search's first group, as a sub-select binding `?item`,
/// or nothing when the search is `text=` over the title alone (a `FILTER` on the `?title`
/// the listing binds anyway, as it always was) or there is no search.
///
/// ★ **The text pattern FIRST, and the item pattern after** (ledger #3803). Each field's
/// literals are scanned and filtered before anything joins them to an item: a search over
/// bodies and comments written the other way round, every item first and then its comments,
/// ran past the store's 5 s budget on a 664-item, 2,454-comment ledger. Bodies and comments
/// share `ledger:body`, so asked for together they are ONE scan, each matching subject then
/// taken to its item (a comment's `ledger:onItem`, or the subject itself).
///
/// ⚠ Every term reaches the query as a literal ([`literal`]) and, under `whole_word`, as a
/// regex-ESCAPED literal ([`word_pattern`]): a term is data, never SPARQL and never a pattern.
fn search_lead(filter: &Filter) -> String {
    if filter.is_title_text() {
        return String::new();
    }
    let fields = filter.search.fields;
    let candidates = filter.search.candidates.as_deref();
    let lead = if let Some(phrase) = &filter.search.phrase {
        search_branches(fields, 1 + filter.groups().len(), true, candidates, |hay| {
            phrase_test(hay, &phrase_pattern(phrase))
        })
    } else if let Some(group) = filter.groups().first() {
        search_branches(fields, 0, true, candidates, |hay| {
            terms_test(hay, group, filter.search.whole_word)
        })
    } else {
        return String::new();
    };
    format!("{{ SELECT DISTINCT ?item WHERE {{ {lead} }} }}\n")
}

/// One search group across its fields. Each branch starts at its text when leading the
/// query, or at the item when the surrounding query has already selected an item.
fn search_branches(
    fields: Fields,
    n: usize,
    lead: bool,
    candidates: Option<&str>,
    test: impl FnOnce(&str) -> String,
) -> String {
    let hay = format!("?searchHay{n}");
    let test = test(&hay);
    let (title, body, on_item) = (v::ext::TITLE, v::BODY, v::ON_ITEM);
    let values = |subject| {
        candidates
            .map(|list| format!("VALUES {subject} {{ {list} }} "))
            .unwrap_or_default()
    };
    let item_values = values("?item");
    let mut branches = Vec::new();
    if fields.title {
        branches.push(format!(
            "{{ {item_values}?item <{title}> {hay} . FILTER({test}) }}"
        ));
    }
    match (fields.body, fields.comments, lead) {
        (true, true, true) => branches.push(format!(
            "{{ {{ {}?searchSubject{n} <{body}> {hay} . FILTER({test}) }}\n  \
             OPTIONAL {{ ?searchSubject{n} <{on_item}> ?searchOn{n} }}\n  \
             BIND(COALESCE(?searchOn{n}, ?searchSubject{n}) AS ?item) }}",
            values(&format!("?searchSubject{n}"))
        )),
        (false, true, true) => branches.push(format!(
            "{{ {{ {}?searchComment{n} <{body}> {hay} . FILTER({test}) }}\n  \
             ?searchComment{n} <{on_item}> ?item . }}",
            values(&format!("?searchComment{n}"))
        )),
        (in_body, in_comments, _) => {
            if in_body {
                branches.push(format!(
                    "{{ {item_values}?item <{body}> {hay} . FILTER({test}) }}"
                ));
            }
            if in_comments {
                branches.push(format!(
                    "{{ ?searchComment{n} <{on_item}> ?item ; <{body}> {hay} . FILTER({test}) }}"
                ));
            }
        }
    }
    branches.join("\n  UNION ")
}

pub(crate) fn text_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

fn phrase_pattern(phrase: &str) -> String {
    let word = r"\p{Alphabetic}\p{Number}";
    let separator = format!("[^{word}]");
    let tokens = text_words(phrase)
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join(&format!("{separator}+"));
    format!("(?:^|{separator})({tokens})(?:{separator}|$)")
}

fn phrase_test(hay: &str, pattern: &str) -> String {
    format!(
        "isLiteral({hay}) && REGEX(STR({hay}), {}, \"i\")",
        literal(pattern)
    )
}

fn terms_test(hay: &str, terms: &[&str], whole_word: bool) -> String {
    terms
        .iter()
        .map(|term| term_test(hay, term, whole_word))
        .collect::<Vec<_>>()
        .join(" || ")
}

/// Whether the literal in `hay` holds `term`: case-insensitively as a substring, the test
/// `text=` has always made, or under `whole_word` at word boundaries.
fn term_test(hay: &str, term: &str, whole_word: bool) -> String {
    if whole_word {
        format!("REGEX(STR({hay}), {}, \"i\")", literal(&word_pattern(term)))
    } else {
        format!("CONTAINS(LCASE(STR({hay})), LCASE({}))", literal(term))
    }
}

/// The regular expression `whole_word=true` matches `term` with: the term regex-ESCAPED, so
/// every character in it stands for itself, between `\b` assertions at each end that is a
/// word character. An end that is not (`c++`, `#12`) has no boundary to assert, so it is
/// matched as written.
///
/// ★ Escaped by `regex::escape`, the same crate and function the store's evaluator escapes a
/// `REGEX(…, "q")` pattern with, so the escaping is the evaluator's own grammar, not a copy.
pub(crate) fn word_pattern(term: &str) -> String {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    format!(
        "{}{}{}",
        if word(term.chars().next()) { "\\b" } else { "" },
        regex::escape(term),
        if word(term.chars().next_back()) {
            "\\b"
        } else {
            ""
        },
    )
}

/// Where the first of `terms` to occur in `hay` starts and ends (byte offsets into `hay`),
/// by the test [`term_test`] makes in the query, or `None` when none occurs.
///
/// The substring test lowercases both sides as SPARQL's `LCASE` does (Rust's
/// `to_lowercase`, which the store's evaluator calls) and maps the hit back to `hay`'s own
/// characters; the whole-word test compiles [`word_pattern`] case-insensitively, as the
/// evaluator compiles `REGEX(…, "i")`.
pub(crate) fn first_hit(hay: &str, terms: &[&str], whole_word: bool) -> Option<(usize, usize)> {
    let mut lowered = String::new();
    // The byte in `hay` each byte of `lowered` came from.
    let mut origin = Vec::new();
    if !whole_word {
        for (at, c) in hay.char_indices() {
            for lower in c.to_lowercase() {
                let before = lowered.len();
                lowered.push(lower);
                origin.extend(std::iter::repeat_n(at, lowered.len() - before));
            }
        }
    }
    let end_of = |from: usize| {
        hay[from..]
            .chars()
            .next()
            .map_or(hay.len(), |c| from + c.len_utf8())
    };
    terms
        .iter()
        .filter_map(|term| {
            if whole_word {
                let found = regex::RegexBuilder::new(&word_pattern(term))
                    .case_insensitive(true)
                    .build()
                    .ok()?
                    .find(hay)?;
                Some((found.start(), found.end()))
            } else {
                let term = term.to_lowercase();
                let at = lowered.find(&term)?;
                let start = origin.get(at).copied().unwrap_or(hay.len());
                let end = match at + term.len() {
                    0 => start,
                    last => end_of(origin[last - 1]),
                };
                Some((start, end))
            }
        })
        .min()
}

/// How many characters of context an excerpt keeps on each side of its hit.
const EXCERPT_CONTEXT: usize = 40;

/// A short window of `hay` around the hit at `start..end`: up to [`EXCERPT_CONTEXT`]
/// characters each side, `…` where it was cut, and every run of whitespace (a newline
/// included) one space, so an excerpt is one line on every face.
pub(crate) fn excerpt(hay: &str, (start, end): (usize, usize)) -> String {
    let before: Vec<char> = hay[..start].chars().collect();
    let after: Vec<char> = hay[end..].chars().collect();
    let cut_before = before.len() > EXCERPT_CONTEXT;
    let cut_after = after.len() > EXCERPT_CONTEXT;
    let window: String = before[before.len().saturating_sub(EXCERPT_CONTEXT)..]
        .iter()
        .chain(hay[start..end].chars().collect::<Vec<_>>().iter())
        .chain(after[..after.len().min(EXCERPT_CONTEXT)].iter())
        .collect();
    let mut text = window.split_whitespace().collect::<Vec<_>>().join(" ");
    if cut_before {
        text.insert(0, '…');
    }
    if cut_after {
        text.push('…');
    }
    text
}

/// Where one row matched a search: the field (`title`, `body` or `comments`) and a short
/// window of its text around the first hit there ([`excerpt`]). For `comments`, the first
/// comment, oldest first, that holds a hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hit {
    pub field: &'static str,
    pub excerpt: String,
}

/// Where each of `items` matched `filter`'s search, one [`Hit`] per field that holds a term,
/// in `match=` order; an empty map when the filter searches nothing.
///
/// ★ **Found from the store's text, whatever the row shows** (ledger #3803): the title and
/// body from the record already loaded (a row's `omit=body` blanks only what it renders), and
/// the comments by one query per list of items that reads only the comments holding a term,
/// under the same graph grant as the listing. So a row that leaves its body and comments out
/// still says why it matched.
pub(crate) async fn matches_for(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
    items: &[&Item],
) -> Result<BTreeMap<String, Vec<Hit>>> {
    let mut found: BTreeMap<String, Vec<Hit>> = BTreeMap::new();
    if !filter.searches() || items.is_empty() {
        return Ok(found);
    }
    let terms = filter.terms();
    let whole_word = filter.search.whole_word;
    let fields = filter.search.fields;
    let phrase = filter.search.phrase.as_deref().map(phrase_pattern);
    let phrase_match = phrase.as_ref().and_then(|pattern| {
        regex::RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .ok()
    });
    let hit = |field: &'static str, hay: &str| {
        let phrase_hit = phrase_match
            .as_ref()
            .and_then(|pattern| pattern.captures(hay))
            .and_then(|groups| groups.get(1))
            .map(|m| (m.start(), m.end()));
        first_hit(hay, &terms, whole_word)
            .into_iter()
            .chain(phrase_hit)
            .min()
            .map(|at| Hit {
                field,
                excerpt: excerpt(hay, at),
            })
    };
    for item in items {
        let hits = found.entry(item.iri.clone()).or_default();
        if fields.title {
            hits.extend(hit("title", &item.title));
        }
        if fields.body {
            hits.extend(hit("body", &item.body));
        }
    }
    if fields.comments {
        let test = filter.hit_test("?body");
        let mut seen = BTreeSet::new();
        for values in values_lists(items.iter().map(|i| i.iri.as_str()))? {
            let query = format!(
                "SELECT ?item ?body WHERE {{ {} }} ORDER BY ?item ?created ?comment",
                client.in_graph(&format!(
                    "VALUES ?item {{ {values} }}\n\
                     ?comment <{on_item}> ?item ;\n  <{body}> ?body ;\n  <{created}> ?created .\n\
                     FILTER({test})",
                    on_item = v::ON_ITEM,
                    body = v::BODY,
                    created = v::ext::CREATED,
                ))
            );
            for row in client.select(&query).await? {
                let (Some(item), Some(body)) = (row.get("item"), row.get("body")) else {
                    continue;
                };
                if seen.contains(&item.value) {
                    continue;
                }
                if let Some(hit) = hit("comments", &body.value) {
                    seen.insert(item.value.clone());
                    found.entry(item.value.clone()).or_default().push(hit);
                }
            }
        }
    }
    Ok(found)
}

/// The properties an item must carry for anything here to read it.
///
/// ★ **Assume an editor got there first.** A ledger whose items can only be changed
/// through its own Sink is not the thing anyone wants: the point of durable, inspectable
/// state is that a human in an editor — or an LLM harness, or a merge — can touch it out
/// of band, and this backend is no different (`urn:iki:store:graph-update` is open to
/// anyone holding this graph's write grant, and `urn:iki:store:{update,load}` to anyone
/// holding the store's broad one). So an
/// out-of-band write is a FIRST-CLASS PATH, not corruption, and the consequence is that
/// the model has to be checked on READ as well as on write: the Sink's refusal never ran.
///
/// This list is that hook, used by both directions — the reader ([`defects`]) and any
/// future lint over the corpus.
pub const REQUIRED: [&str; 5] = [
    v::NUMBER,
    v::ext::TITLE,
    v::STATUS,
    v::ext::CREATED,
    v::ext::MODIFIED,
];

/// Items in the graph that the readers here cannot see, and what is wrong with each —
/// `missing ledger:number`, or `unreadable ledger:number "twelve"`.
///
/// Reported rather than silently skipped: an item a hand-edit made unreadable would
/// otherwise vanish from every listing while still being *in* the ledger, which is the
/// worst of both — the work is neither visible nor gone.
///
/// ⚠ **Present is not the same as readable.** Until 0.2.1 this asked only whether each
/// required property was there. An editor writing `dcterms:created` as an `xsd:date` — a
/// perfectly good RDF date — left it present, so nothing was reported, and the reader,
/// which needs an `xsd:dateTime`, dropped the item: gone from `items` and `next`, and "no
/// ledger item" from its own IRI, while it sat in the graph. So the values the reader
/// parses are parsed here too, by the same functions.
///
/// ★ **And readable is not the same as listable** (ledger #866). Since 0.4.2 a timestamp
/// the reader cannot use is treated as absent and the other one stands in for it, so an
/// item with ONE readable timestamp is listed — carrying its defects in
/// [`Item::defects`] — and is not reported here. What is reported here is exactly what
/// the readers drop: no title or status, no readable `ledger:number` (the item's name in
/// every face, which nothing can stand in for), or no readable timestamp at all. Each such
/// item is reported with EVERY defect it has, so one edit can fix it.
pub async fn defects(client: &StoreClient<'_, '_>) -> Result<Vec<(String, Vec<String>)>> {
    /// What one subject has, as the two queries below see it.
    #[derive(Default)]
    struct Seen {
        defects: Vec<String>,
        unnamed: bool,
        number: bool,
        time: bool,
    }
    let values = REQUIRED
        .iter()
        .map(|p| format!("<{p}>"))
        .collect::<Vec<_>>()
        .join(" ");
    let query = format!(
        "SELECT ?item ?missing WHERE {{ {} }} ORDER BY ?item ?missing",
        client.in_graph(&format!(
            "?item <{type_}> <{class}> .\nVALUES ?missing {{ {values} }}\n\
             FILTER NOT EXISTS {{ ?item ?missing ?any }}",
            type_ = v::ext::TYPE,
            class = v::ITEM_CLASS,
        ))
    );
    let mut by_item: BTreeMap<String, Seen> = BTreeMap::new();
    for row in client.select(&query).await? {
        let (Some(item), Some(missing)) = (row.get("item"), row.get("missing")) else {
            continue;
        };
        let seen = by_item.entry(item.value.clone()).or_default();
        seen.defects
            .push(format!("missing {}", short_name(&missing.value)));
        if missing.value == v::ext::TITLE || missing.value == v::STATUS {
            seen.unnamed = true;
        }
    }
    // The values the reader parses, parsed. A property with several values (another
    // hand edit) is checked value by value.
    let query = format!(
        "SELECT ?item ?p ?value WHERE {{ {} }} ORDER BY ?item ?p ?value",
        client.in_graph(&format!(
            "?item <{type_}> <{class}> .\nVALUES ?p {{ <{number}> <{created}> <{modified}> }}\n\
             ?item ?p ?value .",
            type_ = v::ext::TYPE,
            class = v::ITEM_CLASS,
            number = v::NUMBER,
            created = v::ext::CREATED,
            modified = v::ext::MODIFIED,
        ))
    );
    for row in client.select(&query).await? {
        let (Some(item), Some(p), Some(value)) = (row.get("item"), row.get("p"), row.get("value"))
        else {
            continue;
        };
        let seen = by_item.entry(item.value.clone()).or_default();
        let readable = if p.value == v::NUMBER {
            let readable = value.as_i64().is_some();
            seen.number |= readable;
            readable
        } else {
            let readable = millis(&value.value).is_some();
            seen.time |= readable;
            readable
        };
        if !readable {
            seen.defects.push(unreadable(&p.value, &value.value));
        }
    }
    Ok(by_item
        .into_iter()
        .filter(|(_, seen)| seen.unnamed || !seen.number || !seen.time)
        .map(|(item, seen)| (item, seen.defects))
        .collect())
}

/// A `ledger:number` lexical form [`Binding::as_i64`](crate::sparql) surely reads: an
/// optional sign and at most 18 digits, which always fits an `i64`.
const SURE_NUMBER: &str = "^[+-]?[0-9]{1,18}$";

/// A timestamp lexical form [`millis`] surely reads: a year from 1970, a real month,
/// day, hour, minute and second, an optional fraction, and `Z` or no zone. Narrower than
/// [`millis`] on purpose (no offsets, no leap second, no surrounding space): a value
/// outside it is only a reason to run the full check, never a verdict.
const SURE_TIME: &str = "^(19[7-9][0-9]|[2-9][0-9]{3})-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])\
                         T([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9]([.][0-9]+)?[Zz]?$";

/// Whether [`defects`] could find anything in this graph: one `ASK`, no rows, no
/// `ORDER BY` — the probe that keeps the corpus check off the listing path (ledger #3255).
///
/// ★ **Exact in the direction that matters.** `false` means every typed item has a title,
/// a status, a number in `SURE_NUMBER` and a timestamp in `SURE_TIME`, and each of
/// those values is one the reader parses, so [`defects`] would return nothing. `true`
/// means some item falls outside that, and the caller runs [`defects`] for the verdict:
/// an item stamped with an offset is a false alarm that costs the full check, never a
/// missed report. `tests/unreadable_probe.rs` holds the two together.
///
/// ⚠ **Why not a COUNT of typed items against a COUNT of the listed pattern.** That
/// compares presence, and present is not readable (see [`defects`]): `ledger:number
/// "twelve"` or two `xsd:date` timestamps leave both counts equal while the reader drops
/// the item. So the probe tests the values the reader parses, in the store.
pub async fn may_have_defects(client: &StoreClient<'_, '_>) -> Result<bool> {
    client
        .ask(&defect_probe_query(&client.ledger().graph()))
        .await
}

/// The `ASK` [`may_have_defects`] sends, over the named graph — public so a test can hold
/// it against [`defects`] through the store's own door.
pub fn defect_probe_query(graph: &str) -> String {
    format!(
        "ASK WHERE {{ GRAPH <{graph}> {{ ?item <{type_}> <{class}> .\n\
         FILTER(NOT EXISTS {{ ?item <{title}> ?title }}\n\
           || NOT EXISTS {{ ?item <{status}> ?status }}\n\
           || NOT EXISTS {{ ?item <{number}> ?number \
                FILTER(REGEX(STR(?number), \"{SURE_NUMBER}\")) }}\n\
           || NOT EXISTS {{ VALUES ?p {{ <{created}> <{modified}> }} ?item ?p ?time \
                FILTER(REGEX(STR(?time), \"{SURE_TIME}\")) }}) }} }}",
        type_ = v::ext::TYPE,
        class = v::ITEM_CLASS,
        title = v::ext::TITLE,
        status = v::STATUS,
        number = v::NUMBER,
        created = v::ext::CREATED,
        modified = v::ext::MODIFIED,
    )
}

/// One unreadable value, in the words every face reports it in.
fn unreadable(predicate: &str, value: &str) -> String {
    format!("unreadable {} {value:?}", short_name(predicate))
}

/// A predicate IRI as a reader recognizes it.
fn short_name(iri: &str) -> String {
    match iri {
        p if p == v::NUMBER => "ledger:number".to_string(),
        p if p == v::STATUS => "ledger:status".to_string(),
        p if p == v::ext::TITLE => "dcterms:title".to_string(),
        p if p == v::ext::CREATED => "dcterms:created".to_string(),
        p if p == v::ext::MODIFIED => "dcterms:modified".to_string(),
        other => other.to_string(),
    }
}

/// What is wrong with one subject, for the error a single-item read gives.
pub async fn defects_of(client: &StoreClient<'_, '_>, iri: &str) -> Result<Vec<String>> {
    Ok(defects(client)
        .await?
        .into_iter()
        .find(|(item, _)| item == iri)
        .map(|(_, missing)| missing)
        .unwrap_or_default())
}

/// Load the items a filter selects, newest-updated first (kata's order, and the one a
/// human reading a list expects). `limit: 0` means 500 — a LISTING's bound, for a human
/// reading down a page.
///
/// ⚠ **Never the pool for a computation over the ledger.** A bound that is right for a
/// page is wrong for "is this blocked": `urn:iki:ledger:next` read its pool through here
/// until 0.2.1, so with more than 500 open items the oldest fell out — an older p0 was never
/// offered, and an item whose blocker fell out was offered as ready. That reads
/// [`load_open_items`], which has no bound.
///
/// The page is `filter.offset` items in, `limit` long. **This is a page, not the set**: say
/// so beside it with [`count_items`], which is what `urn:iki:ledger:items` does — until 0.6.1
/// its footer said `50 item(s)` over a ledger of 385, and a reader took it for the total
/// (ledger #419).
pub async fn load_items(client: &StoreClient<'_, '_>, filter: &Filter) -> Result<Vec<Item>> {
    Ok(load_page(client, filter).await?.0)
}

/// [`load_items`] and the [`count_items`] of the same filter, both decided by ONE query.
///
/// ★ **One read, so the page and the total describe one ledger** (ledger #1741). The listing
/// chose its page, and then counted, in two queries: an append landing between them answered
/// `count: 3, total: 4` over a page that held every match, and a client paging until it had
/// seen `total` asked for an item no answer it had read contained. The page's IRIs and the
/// count and the selected records are one SELECT, evaluated over one snapshot of the
/// store. Loading records in a later query would let a close remove a counted row.
pub(crate) async fn load_page(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
) -> Result<(Vec<Item>, usize)> {
    load_counted(client, filter, ItemSelection::Page, true).await
}

/// Every matching item, before a shared listing sort and its page selection, and the
/// [`count_items`] of the same filter from the SAME query (ledger #1741), so the page later
/// cut from this set and the total agree. Explicit sorts need the whole set; a recency page
/// cannot supply an older blocker.
pub(crate) async fn load_matching_items(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
) -> Result<(Vec<Item>, usize)> {
    load_counted(client, filter, ItemSelection::All, true).await
}

/// The page length a listing uses for `filter.limit`: the limit, or 500 for `0`.
pub fn page_limit(filter: &Filter) -> usize {
    if filter.limit == 0 {
        500
    } else {
        filter.limit
    }
}

/// How many items a filter admits — the whole set, whatever page [`load_items`] returns.
///
/// ★ **A COUNT, not the length of a page.** The two are different numbers, and reporting the
/// second as the first is the defect ledger #419 records. Counted over the pattern a listing
/// pages through, so an item present but unreadable is counted here and reported, not
/// listed, by the listing's ⚠ footer ([`defects`]).
pub async fn count_items(client: &StoreClient<'_, '_>, filter: &Filter) -> Result<usize> {
    let query = format!(
        "SELECT ?listed WHERE {{ {} }}",
        count_subquery(client, filter)?
    );
    Ok(listed_total(&client.select(&query).await?))
}

/// The count [`count_items`] makes, as a subquery binding `?listed`, so a query that selects
/// rows can carry the total in the same read (ledger #1741).
fn count_subquery(client: &StoreClient<'_, '_>, filter: &Filter) -> Result<String> {
    Ok(format!(
        "{{ SELECT (COUNT(DISTINCT ?item) AS ?listed) WHERE {{ {} }} }}",
        client.in_graph(&filtered(filter, &listed_pattern())?)
    ))
}

/// The `?listed` a [`count_subquery`] bound: on every row, so the first is enough; `0` when
/// there is no row at all.
fn listed_total(rows: &[Row]) -> usize {
    rows.first()
        .and_then(|row| row.get("listed"))
        .and_then(|n| n.as_i64())
        .map(|n| n.max(0) as usize)
        .unwrap_or(0)
}

/// The triple patterns every listed item matches, before the filter's own clauses.
fn listed_pattern() -> String {
    format!(
        "?item <{type_}> <{item_class}> ;\n  <{number}> ?number ;\n  <{title}> ?title ;\n  \
         <{status}> ?status .\n",
        type_ = v::ext::TYPE,
        item_class = v::ITEM_CLASS,
        number = v::NUMBER,
        title = v::ext::TITLE,
        status = v::STATUS,
    )
}

/// Select page subjects before joining their records, so multiple values of a property
/// cannot split one item across pages. The count and records join this in the same query.
///
/// ★ **The filter clauses BEFORE the two timestamp OPTIONALs** (ledger #3258). Written the
/// other way round, the evaluator left-joined `created` and `modified` onto every item in
/// the ledger, closed ones included, and only then kept the matches: at 10x (11,320 open of
/// 36,320 items) that join was 0.21 s of the page's 0.22 s, and grouping and sorting were
/// the rest. Filtered first, it is about 0.07 s. The filter clauses bind only `?item`,
/// `?title` and variables of their own, never `?created` or `?modified`, so the order
/// changes the cost and not the rows.
fn page_pattern(client: &StoreClient<'_, '_>, filter: &Filter) -> Result<String> {
    Ok(format!(
        "{{ SELECT ?item (MAX({RECENCY}) AS ?recency) (MAX(?number) AS ?n) WHERE {{ {page} }} \
         GROUP BY ?item ORDER BY DESC(?recency) DESC(?n) ?item LIMIT {limit} OFFSET {offset} }}",
        page = client.in_graph(&format!(
            "{}OPTIONAL {{ ?item <{created}> ?created }}\n\
             OPTIONAL {{ ?item <{modified}> ?modified }}\n",
            filtered(filter, &listed_pattern())?,
            created = v::ext::CREATED,
            modified = v::ext::MODIFIED,
        )),
        limit = page_limit(filter),
        offset = filter.offset,
    ))
}

/// The candidates for the first `filter.limit` items (from the start; `filter.offset` is
/// ignored) of a listing sorted by one timestamp, and the [`count_items`] of the filter, from
/// ONE query (ledger #4722), as [`load_page`] reads them for the default sort.
///
/// ★ **A superset of the page, never a guess at it.** The store orders by its own
/// `xsd:dateTime` cast, and [`Item`] by [`millis`]; on a value in the canonical form the
/// ledger writes (`YYYY-MM-DDThh:mm:ss[.fff]Z`, from 1970, a valid date) the two agree to the
/// millisecond, and elsewhere they may not. So the candidates are the first `limit` items
/// whose number and timestamps are all canonical, in the order the reader would put them,
/// and EVERY matching item with a value that is not. The caller sorts the candidates with
/// the listing's own sort and cuts the page: the items it returns, and their order, are what
/// sorting the whole match would give, and only the page's records are read.
pub(crate) async fn load_timestamp_candidates(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
    key: TimestampKey,
    descending: bool,
) -> Result<(Vec<Item>, usize)> {
    load_counted(
        client,
        filter,
        ItemSelection::Timestamp(key, descending),
        true,
    )
    .await
}

/// A `FILTER` expression true when `var` is a timestamp on which the store's cast and
/// [`millis`] agree: canonical form, UTC, at most three fraction digits, from 1970, and a
/// date the cast accepts.
fn canonical_timestamp(var: &str) -> String {
    format!(
        "(isLiteral({var}) && REGEX(STR({var}), \"^(19[7-9][0-9]|[2-9][0-9][0-9][0-9])-[0-9][0-9]-[0-9][0-9]T([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](\\\\.[0-9]{{1,3}})?Z$\") \
         && COALESCE(isLiteral(<{dt}>(STR({var}))), false))",
        dt = v::ext::XSD_DATETIME,
    )
}

/// A `FILTER` expression true when `var` is an item number [`Binding::as_i64`] reads and the
/// store orders numerically, the same way.
///
/// [`Binding::as_i64`]: sparql::Binding::as_i64
fn canonical_number(var: &str) -> String {
    format!(
        "(isLiteral({var}) && DATATYPE({var}) = <{int}> && REGEX(STR({var}), \"^(0|[1-9][0-9]{{0,17}})$\"))",
        int = v::ext::XSD_INTEGER,
    )
}

/// The sub-select [`load_timestamp_candidates`] joins its records to: `?item` for each
/// candidate.
///
/// The key is [`Item`]'s rule in SPARQL: the earliest `created` or else the latest
/// `modified` for [`TimestampKey::Created`], the latest `modified` or else the earliest
/// `created` for [`TimestampKey::Modified`]; ties by number descending, then IRI, as
/// [`items_from_rows`] and the shared listing sort break them.
///
/// ⚠ **The key is filtered OUTSIDE the grouping select, not in a `HAVING`.** The store does
/// not see a projected aggregate alias in `HAVING`: `HAVING(BOUND(?key))` dropped every
/// group, so the first draft's candidates were only the items with a doubtful value and its
/// pages were wrong. An item with no timestamp at all has no key and is not listed anyway;
/// left in, it would sort first ascending and take a place on the page from a listed one.
fn timestamp_candidates_pattern(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
    key: TimestampKey,
    descending: bool,
) -> Result<String> {
    let dt = v::ext::XSD_DATETIME;
    let expression = match key {
        TimestampKey::Created => format!("COALESCE(MIN(<{dt}>(?created)), MAX(<{dt}>(?modified)))"),
        TimestampKey::Modified => {
            format!("COALESCE(MAX(<{dt}>(?modified)), MIN(<{dt}>(?created)))")
        }
    };
    let direction = if descending { "DESC" } else { "ASC" };
    let listed = filtered(filter, &listed_pattern())?;
    let created = v::ext::CREATED;
    let modified = v::ext::MODIFIED;
    let number = v::NUMBER;
    let doubtful = format!(
        "{{ ?item <{created}>|<{modified}> ?doubt . FILTER(!{ok}) }} UNION \
         {{ ?item <{number}> ?doubt . FILTER(!{number_ok} || ?doubt != ?number) }}",
        ok = canonical_timestamp("?doubt"),
        number_ok = canonical_number("?doubt"),
    );
    let ranked = client.in_graph(&format!(
        "{listed}FILTER({number_ok})\n\
         FILTER NOT EXISTS {{ {doubtful} }}\n\
         OPTIONAL {{ ?item <{created}> ?created }}\n\
         OPTIONAL {{ ?item <{modified}> ?modified }}\n",
        number_ok = canonical_number("?number"),
    ));
    let unranked = client.in_graph(&format!("{listed}{{ {doubtful} }}\n"));
    Ok(format!(
        "{{ SELECT DISTINCT ?item WHERE {{ \
         {{ SELECT ?item WHERE {{ \
         {{ SELECT ?item ({expression} AS ?sortKey) (MAX(?number) AS ?n) WHERE {{ {ranked} }} \
         GROUP BY ?item }} FILTER(BOUND(?sortKey)) }} \
         ORDER BY {direction}(?sortKey) DESC(?n) ?item LIMIT {limit} }} \
         UNION {{ SELECT DISTINCT ?item WHERE {{ {unranked} }} }} }} }}",
        limit = page_limit(filter),
    ))
}

/// **Every** open item in the ledger, unfiltered and unbounded — the pool a computation
/// over the whole `blocks` graph needs (readiness, cycles, leverage), because each of
/// those is a property of the ledger and not of a page of it.
pub async fn load_open_items(client: &StoreClient<'_, '_>) -> Result<Vec<Item>> {
    load(client, &Filter::default(), None).await
}

/// [`load_open_items`] of only the open items among `iris`.
pub async fn load_open_items_of(
    client: &StoreClient<'_, '_>,
    iris: &[String],
) -> Result<Vec<Item>> {
    load(client, &Filter::default(), Some(iris)).await
}

/// The IRIs a filter admits, unbounded — so a caller can compute over the whole ledger
/// and narrow afterwards, rather than computing over the narrowed set.
///
/// ★ The same clauses `urn:iki:ledger:items` filters with (`filter_clauses`), so "the
/// items labeled `rust`" means the same thing to `next` as to a listing.
pub async fn matching_iris(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
) -> Result<BTreeSet<String>> {
    let query = format!(
        "SELECT DISTINCT ?item WHERE {{ {} }}",
        client.in_graph(&filtered(
            filter,
            &format!(
                "?item <{type_}> <{item_class}> ; <{title}> ?title .\n",
                type_ = v::ext::TYPE,
                item_class = v::ITEM_CLASS,
                title = v::ext::TITLE,
            )
        )?)
    );
    Ok(client
        .select(&query)
        .await?
        .iter()
        .filter_map(|row| row.get("item").map(|b| b.value.clone()))
        .collect())
}

/// Every item the filter admits, or only those of `page` when one is given.
async fn load(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
    page: Option<&[String]>,
) -> Result<Vec<Item>> {
    let selection = page.map_or(ItemSelection::All, ItemSelection::Iris);
    Ok(load_counted(client, filter, selection, false).await?.0)
}

#[derive(Clone, Copy)]
enum ItemSelection<'a> {
    All,
    Iris(&'a [String]),
    Page,
    /// The candidates for the first `filter.limit` items of a sort by one timestamp
    /// ([`load_timestamp_candidates`]).
    Timestamp(TimestampKey, bool),
}

impl ItemSelection<'_> {
    /// Whether a sub-select inside the query chose the subjects whose records it reads.
    fn is_paged(self) -> bool {
        matches!(self, Self::Page | Self::Timestamp(..))
    }
}

/// The timestamp a listing sorts by, when it sorts by exactly one (ledger #4722).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TimestampKey {
    /// [`Item::created`].
    Created,
    /// [`Item::modified`].
    Modified,
}

/// [`load`], and with `counted` the [`count_items`] of the filter from the same query: a
/// 1-row count subquery joined to every row, so the set and its total are one read (ledger
/// #1741). Without `counted` the total is `0`.
async fn load_counted(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
    selection: ItemSelection<'_>,
    counted: bool,
) -> Result<(Vec<Item>, usize)> {
    // ★ A page's records are read for the items its page sub-select chose, which applied the
    // whole filter; a text search is not run again over them (ledger #3803). `text=` over the
    // title alone stays, as it always was: it is a `FILTER` on the `?title` read here anyway.
    let (lead, filters) = if selection.is_paged() && !filter.is_title_text() {
        let mut records = filter.clone();
        records.text = None;
        records.search = Search::default();
        (String::new(), filter_clauses(&records)?)
    } else {
        (search_lead(filter), filter_clauses(filter)?)
    };
    let count = if counted {
        count_subquery(client, filter)?
    } else {
        String::new()
    };
    let listed = if counted { " ?listed" } else { "" };
    // Keep the count even when the page is past the end. The OPTIONAL covers both the
    // selected subjects and their records; neither is read again after this snapshot.
    //
    // ★ **The page sub-select INSIDE the records' graph group, ahead of their patterns**
    // (ledger #3258). Written as a sibling of that group, the evaluator read the records,
    // with their 28 OPTIONALs, of every item in the ledger and only then joined the page's
    // 50 rows. At 10x that was 1.4 s of the listing's 1.65 s query. Joined in the same
    // group, the records are read for the page's items alone, and the query is 0.25 s, the
    // count and the page's own sort. The sub-select names its own graph, so it reads what
    // it read before.
    let (page, start, end) = if let ItemSelection::Timestamp(key, descending) = selection {
        (
            timestamp_candidates_pattern(client, filter, key, descending)?,
            "OPTIONAL {",
            "}",
        )
    } else if matches!(selection, ItemSelection::Page) {
        (page_pattern(client, filter)?, "OPTIONAL {", "}")
    } else {
        (String::new(), "", "")
    };
    // ★ No `ORDER BY` over a timestamp sort's candidates (ledger #4722): [`items_from_rows`]
    // orders the items in Rust anyway, and the candidates are where every timestamp the
    // store cannot order lands (an offset, no zone, an invalid date). Over such a mix the
    // store's sort is not a total order, and its evaluator panicked on it.
    let order = if matches!(selection, ItemSelection::Timestamp(..)) {
        String::new()
    } else {
        format!(" ORDER BY DESC({RECENCY}) DESC(?number)")
    };
    let query = |values: &str| {
        format!(
        "SELECT ?item ?kind ?number ?title ?body ?status ?reason ?priority ?deferred ?author \
         ?revision ?raised ?key ?holder ?purpose ?created ?modified ?state ?claimKind ?lease ?expires \
         ?principal ?epoch ?awaiting ?authorSource ?committer ?committedAt ?createdSource \
         ?modifiedSource ?claimedModified ?closedAt ?closedAtSource{listed} WHERE {{ {count}{start}{}{end} }}{order}",
        client.in_graph(&format!(
            "{page}{values}{lead}?item <{type_}> <{item_class}> ;\n  <{number}> ?number ;\n  <{title}> ?title ;\n  \
             <{status}> ?status .\n\
             OPTIONAL {{ ?item <{created}> ?created }}\n\
             OPTIONAL {{ ?item <{modified}> ?modified }}\n\
             OPTIONAL {{ ?item <{type_}> ?kind . FILTER(?kind != <{item_class}>) }}\n\
             OPTIONAL {{ ?item <{body}> ?body }}\n\
             OPTIONAL {{ ?item <{reason}> ?reason }}\n\
             OPTIONAL {{ ?item <{priority}> ?priority }}\n\
             OPTIONAL {{ ?item <{deferred}> ?deferred }}\n\
             OPTIONAL {{ ?item <{author}> ?author }}\n\
             OPTIONAL {{ ?item <{revision}> ?revision }}\n\
             OPTIONAL {{ ?item <{raised}> ?raised }}\n\
             OPTIONAL {{ ?item <{key}> ?key }}\n\
             OPTIONAL {{ ?item <{holder}> ?holder }}\n\
             OPTIONAL {{ ?item <{purpose}> ?purpose }}\n\
             OPTIONAL {{ ?item <{state}> ?state }}\n\
             OPTIONAL {{ ?item <{claim_kind}> ?claimKind }}\n\
             OPTIONAL {{ ?item <{lease}> ?lease }}\n\
             OPTIONAL {{ ?item <{expires}> ?expires }}\n\
             OPTIONAL {{ ?item <{principal}> ?principal }}\n\
             OPTIONAL {{ ?item <{epoch}> ?epoch }}\n\
             OPTIONAL {{ ?item <{awaiting}> ?awaiting }}\n\
             OPTIONAL {{ ?item <{author_source}> ?authorSource }}\n\
             OPTIONAL {{ ?item <{committer}> ?committer }}\n\
             OPTIONAL {{ ?item <{committed_at}> ?committedAt }}\n\
             OPTIONAL {{ ?item <{created_source}> ?createdSource }}\n\
             OPTIONAL {{ ?item <{modified_source}> ?modifiedSource }}\n\
             OPTIONAL {{ ?item <{claimed_modified}> ?claimedModified }}\n\
             OPTIONAL {{ ?item <{closed_at}> ?closedAt }}\n\
             OPTIONAL {{ ?item <{closed_at_source}> ?closedAtSource }}\n{filters}",
            type_ = v::ext::TYPE,
            item_class = v::ITEM_CLASS,
            number = v::NUMBER,
            title = v::ext::TITLE,
            status = v::STATUS,
            created = v::ext::CREATED,
            modified = v::ext::MODIFIED,
            body = v::BODY,
            reason = v::CLOSED_REASON,
            priority = v::PRIORITY,
            deferred = v::DEFERRED,
            author = v::AUTHOR,
            revision = v::REVISION,
            raised = v::RAISED,
            key = v::KEY,
            holder = v::CLAIMED_BY,
            purpose = v::PURPOSE,
            state = v::STATE,
            claim_kind = v::CLAIM_KIND,
            lease = v::LEASE,
            expires = v::LEASE_EXPIRES,
            principal = v::CLAIM_PRINCIPAL,
            epoch = v::CLAIM_EPOCH,
            awaiting = v::AWAITING,
            author_source = v::AUTHOR_SOURCE,
            committer = v::COMMITTER,
            committed_at = v::COMMITTED_AT,
            created_source = v::CREATED_SOURCE,
            modified_source = v::MODIFIED_SOURCE,
            claimed_modified = v::CLAIMED_MODIFIED,
            closed_at = v::CLOSED_AT,
            closed_at_source = v::CLOSED_AT_SOURCE,
        ))
        )
    };
    // Explicit IRI loads use lists under the store's bound (ledger #1423). A listing
    // instead selects its page inside this query, alongside the count and records.
    let rows = match selection {
        ItemSelection::Iris(iris) => {
            let mut rows = Vec::new();
            for list in values_lists(iris)? {
                rows.extend(
                    client
                        .select(&query(&format!("VALUES ?item {{ {list} }}\n")))
                        .await?,
                );
            }
            rows
        }
        ItemSelection::All | ItemSelection::Page | ItemSelection::Timestamp(..) => {
            client.select(&query("")).await?
        }
    };
    let total = listed_total(&rows);
    let mut items = items_from_rows(&rows);
    // ★ An unbounded load fills by scanning each predicate once (ledger #3257): a `VALUES`
    // list of every item joined with the pattern is superlinear in the store.
    match selection {
        ItemSelection::Iris(_) | ItemSelection::Page | ItemSelection::Timestamp(..) => {
            fill_multivalued(client, &mut items).await?
        }
        ItemSelection::All => fill_by_scan(client, &mut items, MULTIVALUED).await?,
    }
    Ok((items, total))
}

/// Every open item with only what readiness and the ordering policies read (ledger #3257):
/// number, title, kind, status, priority, timestamps, the claim and its lease, deferred,
/// awaiting, the lifecycle state, labels, `about` and `blocks`.
///
/// ★ **Not a record to show.** Body, provenance, parents, related and children are left
/// unread; [`complete`] reloads in full the few items an answer shows. `next` read every
/// open item's whole record through [`load_open_items`], and at 113,200 open items that
/// load took 48 s and its fill 86 s.
pub async fn load_open_for_readiness(client: &StoreClient<'_, '_>) -> Result<Vec<Item>> {
    load_open_readiness(client, None).await
}

/// [`load_open_for_readiness`] of only the open items among `iris` (ledger #5111): a narrowed
/// `next` reads what it admitted and the blockers that decide it, not the whole queue.
pub async fn load_open_for_readiness_of(
    client: &StoreClient<'_, '_>,
    iris: &[String],
) -> Result<Vec<Item>> {
    load_open_readiness(client, Some(iris)).await
}

/// The `blocks` triples of the ledger, blocker to blocked, whatever either end's status: one
/// scan of one sparse predicate, from which a narrowed `next` finds what it must look at.
pub(crate) async fn blocks_edges(
    client: &StoreClient<'_, '_>,
) -> Result<BTreeMap<String, Vec<String>>> {
    let query = format!(
        "SELECT ?item ?o WHERE {{ {} }}",
        client.in_graph(&format!("?item <{}> ?o .", v::BLOCKS))
    );
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in client.select(&query).await? {
        if let (Some(from), Some(to)) = (row.get("item"), row.get("o")) {
            edges
                .entry(from.value.clone())
                .or_default()
                .push(to.value.clone());
        }
    }
    for targets in edges.values_mut() {
        targets.sort_unstable();
        targets.dedup();
    }
    Ok(edges)
}

/// For each of `iris`, how many open items of this ledger it blocks (`ledger:blocks`), for
/// the `blocking` count on `items` and `next` rows (ledger #5263). Read from the edges, so a
/// blocked item counts however `next` excludes it (claimed, awaiting, deferred). Only the
/// ledger's own graph is read, so another ledger's item never counts. An item that blocks
/// no open item is absent.
///
/// ★ "Is it open" is a FILTER EXISTS, not a joined pattern: joined, the store reads every open
/// item for the list, and `items` over 3,000 items took twice as long.
pub(crate) async fn blocking_counts<S: AsRef<str>>(
    client: &StoreClient<'_, '_>,
    iris: impl IntoIterator<Item = S>,
) -> Result<BTreeMap<String, u64>> {
    let mut counts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for list in values_lists(iris)? {
        let query = format!(
            "SELECT DISTINCT ?item ?blocked WHERE {{ {} }}",
            client.in_graph(&format!(
                "VALUES ?item {{ {list} }}\n?item <{blocks}> ?blocked .\n\
                 FILTER EXISTS {{ ?blocked <{type_}> <{class}> ; <{status}> <{open}> }}",
                blocks = v::BLOCKS,
                type_ = v::ext::TYPE,
                class = v::ITEM_CLASS,
                status = v::STATUS,
                open = v::OPEN,
            ))
        );
        for row in client.select(&query).await? {
            if let (Some(item), Some(blocked)) = (row.get("item"), row.get("blocked")) {
                counts
                    .entry(item.value.clone())
                    .or_default()
                    .insert(blocked.value.clone());
            }
        }
    }
    Ok(counts
        .into_iter()
        .map(|(item, blocked)| (item, blocked.len() as u64))
        .collect())
}

/// For each of `iris` that waits on someone, its `ledger:awaitingAt` as stored: when the
/// question or hand-back began to wait (ledger #5263). The latest, should an out-of-band
/// write leave several; an unreadable value reads as none.
pub(crate) async fn awaiting_at_of<S: AsRef<str>>(
    client: &StoreClient<'_, '_>,
    iris: impl IntoIterator<Item = S>,
) -> Result<BTreeMap<String, u64>> {
    let mut at: BTreeMap<String, u64> = BTreeMap::new();
    for list in values_lists(iris)? {
        let query = format!(
            "SELECT ?item ?at WHERE {{ {} }}",
            client.in_graph(&format!(
                "VALUES ?item {{ {list} }}\n?item <{awaiting}> ?whom ; <{stamp}> ?at .",
                awaiting = v::AWAITING,
                stamp = v::AWAITING_AT,
            ))
        );
        for row in client.select(&query).await? {
            if let (Some(item), Some(when)) = (
                row.get("item"),
                row.get("at").and_then(|b| millis(&b.value)),
            ) {
                let entry = at.entry(item.value.clone()).or_insert(when);
                *entry = (*entry).max(when);
            }
        }
    }
    Ok(at)
}

/// Which of `iris` are open items: only their status is read.
pub(crate) async fn open_among<S: AsRef<str>>(
    client: &StoreClient<'_, '_>,
    iris: impl IntoIterator<Item = S>,
) -> Result<BTreeSet<String>> {
    let mut open = BTreeSet::new();
    for list in values_lists(iris)? {
        let query = format!(
            "SELECT DISTINCT ?item WHERE {{ {} }}",
            client.in_graph(&format!(
                "VALUES ?item {{ {list} }}\n{} FILTER EXISTS {{ ?item <{}> <{}> }}",
                listed_pattern(),
                v::STATUS,
                v::OPEN
            ))
        );
        for row in client.select(&query).await? {
            if let Some(item) = row.get("item") {
                open.insert(item.value.clone());
            }
        }
    }
    Ok(open)
}

async fn load_open_readiness(
    client: &StoreClient<'_, '_>,
    only: Option<&[String]>,
) -> Result<Vec<Item>> {
    let leads: Vec<String> = match only {
        None => vec![String::new()],
        Some(iris) => values_lists(iris)?
            .into_iter()
            .map(|list| format!("VALUES ?item {{ {list} }}\n"))
            .collect(),
    };
    let mut rows = Vec::new();
    for lead in &leads {
        rows.extend(load_open_readiness_rows(client, lead).await?);
    }
    let mut items = items_from_rows(&rows);
    if only.is_some() {
        fill_readiness_by_values(client, &mut items).await?;
    } else {
        fill_open_labels(client, &mut items).await?;
        fill_by_scan(client, &mut items, &[v::ABOUT, v::BLOCKS]).await?;
    }
    Ok(items)
}

/// How the whole readiness read finds the open items' labels (ledger #5113). Only one is
/// shipped; the others are kept, under `test-hooks`, so the profile and the oracle can run
/// each in the same build.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelRead {
    /// Every `label` in the graph, kept for the open items in Rust (0.28.6 and before).
    Scan,
    /// `?item ledger:status ledger:open ; ledger:label ?o`: starts from the open items.
    Join,
    /// The scan, with `FILTER EXISTS { ?item ledger:status ledger:open }`.
    Exists,
    /// The open items named in `VALUES` lists, as [`fill_readiness_by_values`] does.
    Values,
}

/// The form a whole `next` uses.
const LABEL_READ: LabelRead = LabelRead::Join;

#[cfg(feature = "test-hooks")]
static LABEL_READ_FOR_TESTS: std::sync::Mutex<Option<LabelRead>> = std::sync::Mutex::new(None);

/// Read labels in `form` instead of the shipped one (`None` restores it). Tests only, under the
/// `test-hooks` feature: it is process-wide.
#[cfg(feature = "test-hooks")]
pub fn set_label_read_for_tests(form: Option<LabelRead>) {
    *LABEL_READ_FOR_TESTS.lock().unwrap() = form;
}

#[cfg(feature = "test-hooks")]
fn label_read() -> LabelRead {
    LABEL_READ_FOR_TESTS.lock().unwrap().unwrap_or(LABEL_READ)
}

#[cfg(not(feature = "test-hooks"))]
fn label_read() -> LabelRead {
    LABEL_READ
}

/// The labels of `items`, every one of them open, for the whole readiness read: read from the
/// open items, so closed history does not add rows (ledger #5113). `about` and `blocks` stay
/// on [`fill_by_scan`]: they are sparse, and joined to `status open` they cost a probe per open
/// item (ledger #5009).
async fn fill_open_labels(client: &StoreClient<'_, '_>, items: &mut [Item]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let open = format!("?item <{}> <{}> .", v::STATUS, v::OPEN);
    let label = format!("?item <{}> ?o .", v::LABEL);
    let bodies: Vec<String> = match label_read() {
        LabelRead::Scan => return fill_by_scan(client, items, &[v::LABEL]).await,
        LabelRead::Join => vec![format!("{open}\n{label}")],
        LabelRead::Exists => vec![format!("{label}\nFILTER EXISTS {{ {open} }}")],
        LabelRead::Values => values_lists(items.iter().map(|item| item.iri.as_str()))?
            .into_iter()
            .map(|list| format!("VALUES ?item {{ {list} }}\n{label}"))
            .collect(),
    };
    let at: HashMap<String, usize> = items
        .iter()
        .enumerate()
        .map(|(i, item)| (item.iri.clone(), i))
        .collect();
    for body in bodies {
        let query = format!("SELECT ?item ?o WHERE {{ {} }}", client.in_graph(&body));
        for row in client.select(&query).await? {
            let (Some(subject), Some(o)) = (row.get("item"), row.get("o")) else {
                continue;
            };
            if let Some(&i) = at.get(&subject.value) {
                items[i].labels.push(o.value.clone());
            }
        }
    }
    for item in items.iter_mut() {
        item.labels.sort();
    }
    Ok(())
}

/// Labels, `about` and `blocks` of `items`, named in `VALUES` lists: cost follows the items,
/// not the graph.
async fn fill_readiness_by_values(client: &StoreClient<'_, '_>, items: &mut [Item]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let at: HashMap<String, usize> = items
        .iter()
        .enumerate()
        .map(|(i, item)| (item.iri.clone(), i))
        .collect();
    for values in values_lists(items.iter().map(|item| item.iri.as_str()))? {
        let query = format!(
            "SELECT ?item ?p ?o WHERE {{ {} }}",
            client.in_graph(&format!(
                "VALUES ?item {{ {values} }}\n?item ?p ?o .\n\
                 FILTER(?p IN (<{}>, <{}>, <{}>))",
                v::LABEL,
                v::ABOUT,
                v::BLOCKS,
            ))
        );
        for row in client.select(&query).await? {
            let (Some(subject), Some(p), Some(o)) = (row.get("item"), row.get("p"), row.get("o"))
            else {
                continue;
            };
            let Some(&i) = at.get(&subject.value) else {
                continue;
            };
            let item = &mut items[i];
            let list = match p.value.as_str() {
                p if p == v::LABEL => &mut item.labels,
                p if p == v::ABOUT => &mut item.about,
                p if p == v::BLOCKS => &mut item.blocks,
                _ => continue,
            };
            list.push(o.value.clone());
        }
    }
    for item in items.iter_mut() {
        item.labels.sort();
        item.about.sort();
        item.blocks.sort();
    }
    Ok(())
}

async fn load_open_readiness_rows(client: &StoreClient<'_, '_>, lead: &str) -> Result<Vec<Row>> {
    // Bind open subjects before the optional joins. EXISTS preserves every stored status
    // value on a subject that also has open, including hand-edited multiple statuses.
    // The row order does not decide anything: `chosen_row` picks a single-valued field of a
    // subject holding several values in Rust (ledger #5112). So the inner select starts from
    // `?item ledger:status ledger:open` (ledger #5009 measured it a fifth faster than
    // `FILTER EXISTS` on every item, on a ledger with four closed items per open one), and
    // still binds every stored status of an open subject, hand-edited duplicates included.
    let query = format!(
        "SELECT ?item ?kind ?number ?title ?status ?priority ?deferred ?holder ?created \
         ?modified ?state ?expires ?awaiting WHERE {{ {} }} \
         ORDER BY DESC({RECENCY}) DESC(?number)",
        client.in_graph(&format!(
            "{{ SELECT ?item ?number ?title ?status WHERE {{ {lead}{opened} {listed} }} }}\n\
             OPTIONAL {{ ?item <{created}> ?created }}\n\
             OPTIONAL {{ ?item <{modified}> ?modified }}\n\
             OPTIONAL {{ ?item <{type_}> ?kind . FILTER(?kind != <{item_class}>) }}\n\
             OPTIONAL {{ ?item <{priority}> ?priority }}\n\
             OPTIONAL {{ ?item <{deferred}> ?deferred }}\n\
             OPTIONAL {{ ?item <{holder}> ?holder }}\n\
             OPTIONAL {{ ?item <{state}> ?state }}\n\
             OPTIONAL {{ ?item <{expires}> ?expires }}\n\
             OPTIONAL {{ ?item <{awaiting}> ?awaiting }}\n",
            listed = listed_pattern(),
            type_ = v::ext::TYPE,
            item_class = v::ITEM_CLASS,
            created = v::ext::CREATED,
            modified = v::ext::MODIFIED,
            priority = v::PRIORITY,
            deferred = v::DEFERRED,
            holder = v::CLAIMED_BY,
            state = v::STATE,
            expires = v::LEASE_EXPIRES,
            awaiting = v::AWAITING,
            opened = format_args!("?item <{}> <{}> .", v::STATUS, v::OPEN),
        ))
    );
    client.select(&query).await
}

/// `items` replaced by their full records, in the same order — for the few items an answer
/// built over [`load_open_for_readiness`] shows. An item gone since is kept as it was.
pub async fn complete(client: &StoreClient<'_, '_>, items: &mut [Item]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let iris: Vec<String> = items.iter().map(|i| i.iri.clone()).collect();
    let mut full: BTreeMap<String, Item> = if iris.len() > COMPLETE_BY_PAGE {
        // Most of the ledger: one unbounded load, filled linearly, is cheaper than `VALUES`.
        let wanted: BTreeSet<&str> = iris.iter().map(String::as_str).collect();
        load(client, &Filter::default(), None)
            .await?
            .into_iter()
            .filter(|i| wanted.contains(i.iri.as_str()))
            .map(|i| (i.iri.clone(), i))
            .collect()
    } else {
        load(client, &Filter::default(), Some(&iris))
            .await?
            .into_iter()
            .map(|i| (i.iri.clone(), i))
            .collect()
    };
    for item in items.iter_mut() {
        if let Some(found) = full.remove(&item.iri) {
            *item = found;
        }
    }
    Ok(())
}

/// Above this many items [`complete`] loads every open item rather than naming them.
const COMPLETE_BY_PAGE: usize = 500;

/// The multi-valued predicates a full record carries.
const MULTIVALUED: &[&str] = &[
    v::LABEL,
    v::ABOUT,
    v::BLOCKS,
    v::PARENT,
    v::RELATED,
    v::CAUSED_BY,
];

/// [`fill_multivalued`] for a set too large to name: one scan per predicate in `predicates`
/// over the whole graph, joined to `items` in Rust, so its cost is linear in the graph. The
/// children are read when `parent` is among them.
///
/// ⚠ Not joined to `status open` (ledger #5009): the store then starts from the open items
/// and probes the predicate once for each, so a sparse predicate (`about`, `blocks`) went
/// from under 20 ms to 0.3 s at 50,000 open items.
/// The dense `label` is the exception: the readiness read takes it from the open items
/// ([`fill_open_labels`], ledger #5113).
async fn fill_by_scan(
    client: &StoreClient<'_, '_>,
    items: &mut [Item],
    predicates: &[&str],
) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let at: HashMap<String, usize> = items
        .iter()
        .enumerate()
        .map(|(i, item)| (item.iri.clone(), i))
        .collect();
    for predicate in predicates {
        let query = format!(
            "SELECT ?item ?o WHERE {{ {} }}",
            client.in_graph(&format!("?item <{predicate}> ?o ."))
        );
        for row in client.select(&query).await? {
            let (Some(subject), Some(o)) = (row.get("item"), row.get("o")) else {
                continue;
            };
            let Some(&i) = at.get(&subject.value) else {
                continue;
            };
            let item = &mut items[i];
            let list = match *predicate {
                p if p == v::LABEL => &mut item.labels,
                p if p == v::ABOUT => &mut item.about,
                p if p == v::BLOCKS => &mut item.blocks,
                p if p == v::PARENT => &mut item.parents,
                p if p == v::RELATED => &mut item.related,
                p if p == v::CAUSED_BY => &mut item.caused_by,
                _ => continue,
            };
            list.push(o.value.clone());
        }
    }
    if predicates.contains(&v::PARENT) {
        // The inbound `parent` edges, from items only (ledger #1454).
        let query = format!(
            "SELECT ?item ?child WHERE {{ {} }}",
            client.in_graph(&format!(
                "?child <{}> ?item ;\n  <{}> <{}> .",
                v::PARENT,
                v::ext::TYPE,
                v::ITEM_CLASS,
            ))
        );
        for row in client.select(&query).await? {
            if let (Some(item), Some(child)) = (row.get("item"), row.get("child")) {
                if let Some(&i) = at.get(&item.value) {
                    items[i].children.push(child.value.clone());
                }
            }
        }
    }
    for item in items.iter_mut() {
        item.children.sort();
        item.children.dedup();
        item.labels.sort();
        item.about.sort();
        item.blocks.sort();
        item.parents.sort();
        item.related.sort();
        item.caused_by.sort();
    }
    Ok(())
}

/// How many bytes of IRIs one `VALUES` list may hold.
///
/// ★ **The store refuses any SPARQL text over 1 MiB** (`MAX_SPARQL_BYTES`), before parsing it:
/// its parser and evaluator recurse, and the bound is a security limit, not a tuning knob. A
/// list of every open item's IRI passed it at about 19,400 items in the default ledger (sooner
/// in a named one, whose IRIs are longer), and `next` then refused on every call (ledger
/// #1423). A quarter of the bound leaves the rest of any query here ample room.
const VALUES_BUDGET: usize = 256 * 1024;

/// A smaller budget, for a test that must cross a list boundary without filing thousands of
/// items; 0 is "the budget above". Only under the non-default `test-hooks` feature: it is
/// process-wide, so in a host it would cut every ledger's reads.
#[cfg(feature = "test-hooks")]
static VALUES_BUDGET_FOR_TESTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Cut `VALUES` lists at `bytes` instead of [`VALUES_BUDGET`] (0 restores it). Tests only,
/// under the `test-hooks` feature.
#[cfg(feature = "test-hooks")]
pub fn set_values_budget_for_tests(bytes: usize) {
    VALUES_BUDGET_FOR_TESTS.store(bytes, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "test-hooks"))]
fn values_budget() -> usize {
    VALUES_BUDGET
}

#[cfg(feature = "test-hooks")]
fn values_budget() -> usize {
    match VALUES_BUDGET_FOR_TESTS.load(std::sync::atomic::Ordering::Relaxed) {
        0 => VALUES_BUDGET,
        bytes => bytes,
    }
}

/// `iris` as the bodies of `VALUES` lists (`<a> <b> …`), in order, each under
/// [`VALUES_BUDGET`] bytes: one query per list, and the caller joins the answers.
pub(crate) fn values_lists<S: AsRef<str>>(
    iris: impl IntoIterator<Item = S>,
) -> Result<Vec<String>> {
    let mut lists = Vec::new();
    let mut list = String::new();
    for iri in iris {
        let term = sparql::iri(iri.as_ref(), "item")?;
        if !list.is_empty() && list.len() + 1 + term.len() > values_budget() {
            lists.push(std::mem::take(&mut list));
        }
        if !list.is_empty() {
            list.push(' ');
        }
        list.push_str(&term);
    }
    if !list.is_empty() {
        lists.push(list);
    }
    Ok(lists)
}

/// Load one item by its IRI, with its multi-valued edges.
pub async fn load_item(client: &StoreClient<'_, '_>, iri: &str) -> Result<Option<Item>> {
    let query = format!(
        "SELECT ?item ?kind ?number ?title ?body ?status ?reason ?priority ?deferred ?author \
         ?revision ?raised ?key ?holder ?purpose ?created ?modified ?state ?claimKind ?lease ?expires \
         ?principal ?epoch ?awaiting ?authorSource ?committer ?committedAt ?createdSource \
         ?modifiedSource ?claimedModified ?closedAt ?closedAtSource WHERE {{ {} }} \
         ORDER BY DESC({RECENCY})",
        client.in_graph(&format!(
            "BIND({subject} AS ?item)\n\
             ?item <{type_}> <{item_class}> ;\n  <{number}> ?number ;\n  <{title}> ?title ;\n  \
             <{status}> ?status .\n\
             OPTIONAL {{ ?item <{created}> ?created }}\n\
             OPTIONAL {{ ?item <{modified}> ?modified }}\n\
             OPTIONAL {{ ?item <{type_}> ?kind . FILTER(?kind != <{item_class}>) }}\n\
             OPTIONAL {{ ?item <{body}> ?body }}\n\
             OPTIONAL {{ ?item <{reason}> ?reason }}\n\
             OPTIONAL {{ ?item <{priority}> ?priority }}\n\
             OPTIONAL {{ ?item <{deferred}> ?deferred }}\n\
             OPTIONAL {{ ?item <{author}> ?author }}\n\
             OPTIONAL {{ ?item <{revision}> ?revision }}\n\
             OPTIONAL {{ ?item <{raised}> ?raised }}\n\
             OPTIONAL {{ ?item <{key}> ?key }}\n\
             OPTIONAL {{ ?item <{holder}> ?holder }}\n\
             OPTIONAL {{ ?item <{purpose}> ?purpose }}\n\
             OPTIONAL {{ ?item <{state}> ?state }}\n\
             OPTIONAL {{ ?item <{claim_kind}> ?claimKind }}\n\
             OPTIONAL {{ ?item <{lease}> ?lease }}\n\
             OPTIONAL {{ ?item <{expires}> ?expires }}\n\
             OPTIONAL {{ ?item <{principal}> ?principal }}\n\
             OPTIONAL {{ ?item <{epoch}> ?epoch }}\n\
             OPTIONAL {{ ?item <{awaiting}> ?awaiting }}\n\
             OPTIONAL {{ ?item <{author_source}> ?authorSource }}\n\
             OPTIONAL {{ ?item <{committer}> ?committer }}\n\
             OPTIONAL {{ ?item <{committed_at}> ?committedAt }}\n\
             OPTIONAL {{ ?item <{created_source}> ?createdSource }}\n\
             OPTIONAL {{ ?item <{modified_source}> ?modifiedSource }}\n\
             OPTIONAL {{ ?item <{claimed_modified}> ?claimedModified }}\n\
             OPTIONAL {{ ?item <{closed_at}> ?closedAt }}\n\
             OPTIONAL {{ ?item <{closed_at_source}> ?closedAtSource }}",
            subject = sparql::iri(iri, "item")?,
            type_ = v::ext::TYPE,
            item_class = v::ITEM_CLASS,
            number = v::NUMBER,
            title = v::ext::TITLE,
            status = v::STATUS,
            created = v::ext::CREATED,
            modified = v::ext::MODIFIED,
            body = v::BODY,
            reason = v::CLOSED_REASON,
            priority = v::PRIORITY,
            deferred = v::DEFERRED,
            author = v::AUTHOR,
            revision = v::REVISION,
            raised = v::RAISED,
            key = v::KEY,
            holder = v::CLAIMED_BY,
            purpose = v::PURPOSE,
            state = v::STATE,
            claim_kind = v::CLAIM_KIND,
            lease = v::LEASE,
            expires = v::LEASE_EXPIRES,
            principal = v::CLAIM_PRINCIPAL,
            epoch = v::CLAIM_EPOCH,
            awaiting = v::AWAITING,
            author_source = v::AUTHOR_SOURCE,
            committer = v::COMMITTER,
            committed_at = v::COMMITTED_AT,
            created_source = v::CREATED_SOURCE,
            modified_source = v::MODIFIED_SOURCE,
            claimed_modified = v::CLAIMED_MODIFIED,
            closed_at = v::CLOSED_AT,
            closed_at_source = v::CLOSED_AT_SOURCE,
        ))
    );
    let rows = client.select(&query).await?;
    let mut items = items_from_rows(&rows);
    fill_multivalued(client, &mut items).await?;
    Ok(items.into_iter().next())
}

/// The number in a short reference — `12`, `#12`, `acme#12` — or `None` when the reference
/// is not a number at all (an opaque id).
///
/// ⚠ **A number qualified with another ledger's name is refused, not looked up.**
/// Numbers restart per ledger, so `acme#12` and `#12` are different items; silently
/// resolving `acme#12` inside the default ledger would act on the wrong one, which is the
/// worst available answer.
fn number_in(ledger: &Ledger, id: &str) -> Result<Option<i64>> {
    let bare = match id.split_once('#') {
        Some((name, rest)) if !name.is_empty() => {
            if name != ledger.name() {
                return Err(Error::InvalidArgument {
                    name: "item".to_string(),
                    detail: format!(
                        "`{id}` names the ledger `{name}`, and this resource is \
                         `{}`. Numbers restart per ledger, so they are different items — \
                         address it at `urn:iki:ledger:{name}:…` instead",
                        ledger.name()
                    ),
                });
            }
            rest
        }
        _ => id.trim_start_matches('#'),
    };
    Ok(bare.parse::<i64>().ok())
}

/// The longest a key may be. Generous for a foreign id (`urn:roborev:finding:` and 32 hex
/// digits is 52), and bounded because a key is stored, indexed and echoed in every answer.
pub const MAX_KEY: usize = 256;

/// The spelling that makes an item reference a KEY rather than a number or an opaque id:
/// `key:{key}` as `item=`, and `urn:iki:ledger:{ledger}:item:key:{key}` as a resource.
///
/// Unambiguous by construction: an opaque id is Crockford base32 and a number is digits, so
/// neither can contain a `:`.
pub const KEY_PREFIX: &str = "key:";

/// Validate a caller's key — the name `append key=` files under and every lookup finds by.
///
/// ASCII letters, digits, `-`, `.`, `_`, `~` and `:`; 1 to [`MAX_KEY`] characters. Compared
/// exactly, case included, and never rewritten: a key that came back different from the one
/// sent would defeat the only thing it is for.
///
/// ⚠ **The shape is fixed so the key is a legal IRI segment AND survives a URL path.** It is
/// addressable as `urn:iki:ledger:item:key:{key}`, and gonk's HTTP door maps an IRI to a
/// path by turning every `:` into a `/` — so a `/` in a key would come back as a `:`, a
/// different key. `#` is refused for the same family of reason: it starts a comment in the
/// engine's grammar, and an IRI fragment in a URL. Both foreign ids the gonk bridges carry
/// (`urn:kata:issue:{uid}`, `urn:roborev:finding:{hex}`) fit as they stand. Widening the set
/// later is additive; narrowing it would strand keys already filed, which is why it starts
/// narrow.
///
/// ★ **An IRI that does not fit is keyed by its digest, and that is the contract** (ledger
/// #1315), for a comment key as for an item key: `{prefix}sha256:{64 lowercase hex}` of the
/// IRI's UTF-8 bytes, with the IRI itself kept in the text. A wider alphabet would not remove
/// the need — an IRI has no length bound and a key must — and `#` and whitespace cannot cross
/// the engine grammar as a `key=` value anyway. The digest form fits with up to 185 characters
/// of prefix (`sha256:` and 64 digits are 71).
///
/// ```
/// use ikigai_ledger::model::parse_key;
/// assert_eq!(parse_key("urn:kata:issue:01JZ0ABC").unwrap(), "urn:kata:issue:01JZ0ABC");
/// assert!(parse_key("").is_err());
/// assert!(parse_key("a/b").is_err());     // would not survive gonk's path mapping
/// assert!(parse_key("a b").is_err());
/// assert!(parse_key("a#b").is_err());     // a comment in the engine grammar
/// assert!(parse_key(&"k".repeat(257)).is_err());
/// // The fallback for an IRI that does not fit:
/// let digest = format!("layer:tasks:report:sha256:{}", "0".repeat(64));
/// assert!(parse_key("https://example.org/report/1").is_err());
/// assert_eq!(parse_key(&digest).unwrap(), digest);
/// ```
pub fn parse_key(key: &str) -> Result<String> {
    let bad = |detail: String| Error::InvalidArgument {
        name: "key".to_string(),
        detail,
    };
    if key.is_empty() {
        return Err(bad(
            "an empty key names nothing; omit `key` to file without one".to_string(),
        ));
    }
    if key.len() > MAX_KEY {
        return Err(bad(format!(
            "a key is at most {MAX_KEY} characters, and this one is {}. An IRI that does \
             not fit is keyed by its digest, `{{prefix}}sha256:{{hex}}`, with the IRI in the text",
            key.len()
        )));
    }
    if let Some(c) = key
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~' | ':')))
    {
        return Err(bad(format!(
            "`{key}` contains {c:?}; a key is ASCII letters, digits, `-`, `.`, `_`, `~` and \
             `:`, so that it is a legal IRI segment (`urn:iki:ledger:item:key:{{key}}`) and \
             survives a URL path unchanged. An IRI that does not fit is keyed by its digest, \
             `{{prefix}}sha256:{{hex}}`, with the IRI in the text"
        )));
    }
    Ok(key.to_string())
}

/// What carries a key in a ledger's live graph: the item, or — once the item is deleted —
/// its tombstone, which keeps the key so it stays taken.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Keyed {
    /// The item's IRI (for a deleted item, the IRI it had).
    pub item: String,
    /// The item's number.
    pub number: i64,
    /// The tombstone's IRI when the item was deleted; `None` while it is live.
    pub tombstone: Option<String>,
    /// What the keyed append filed, as [`filing_fingerprint`] spells it (ledger #4058);
    /// `None` for a key filed before ledger #4058, which is not compared.
    pub fingerprint: Option<String>,
}

/// The fingerprint a keyed append stores beside its key (`ledger:keyFingerprint`, ledger
/// #4058): `sha256:` and 64 lowercase hex digits over the title, the body and the labels, each
/// as the append stores it.
///
/// ★ Labels are a SET in the graph, so they are sorted and repeats dropped first: `bug,import`
/// and `import,bug,bug` file the same item and fingerprint the same. Each field is preceded by
/// its length in bytes, so no title and body can run together into another pair's bytes.
pub fn filing_fingerprint(title: &str, body: &str, labels: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let mut labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    labels.sort_unstable();
    labels.dedup();
    let mut hasher = Sha256::new();
    let mut field = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_be_bytes());
        hasher.update(bytes);
    };
    field(b"ledger:keyFingerprint:1");
    field(title.as_bytes());
    field(body.as_bytes());
    for label in labels {
        field(label.as_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}

/// The item (or the deleted item's tombstone) carrying `key` in this client's ledger.
///
/// A live item wins over a tombstone, and the lowest IRI over the rest: at most one subject
/// can carry a key through this crate's own writes, so a tie is an out-of-band edit, and
/// the answer is at least the same one every time.
pub async fn find_by_key(client: &StoreClient<'_, '_>, key: &str) -> Result<Option<Keyed>> {
    let query = format!(
        "SELECT ?s ?class ?number ?deleted ?fingerprint WHERE {{ {} }} ORDER BY ?class ?s LIMIT 1",
        client.in_graph(&format!(
            "?s <{key_p}> {key} ; <{type_}> ?class ; <{number}> ?number .\n\
             VALUES ?class {{ <{item}> <{tombstone}> }}\n\
             OPTIONAL {{ ?s <{deleted}> ?deleted }}\n\
             OPTIONAL {{ ?s <{fingerprint_p}> ?fingerprint }}",
            key_p = v::KEY,
            fingerprint_p = v::KEY_FINGERPRINT,
            key = literal(key),
            type_ = v::ext::TYPE,
            number = v::NUMBER,
            item = v::ITEM_CLASS,
            tombstone = v::TOMBSTONE_CLASS,
            deleted = v::DELETED_ITEM,
        ))
    );
    Ok(client.select(&query).await?.first().and_then(|row| {
        let subject = row.get("s")?.value.clone();
        let number = row.get("number")?.as_i64()?;
        let fingerprint = row.get("fingerprint").map(|f| f.value.clone());
        if row.get("class")?.value == v::TOMBSTONE_CLASS {
            Some(Keyed {
                item: row.get("deleted")?.value.clone(),
                number,
                tombstone: Some(subject),
                fingerprint,
            })
        } else {
            Some(Keyed {
                item: subject,
                number,
                tombstone: None,
                fingerprint,
            })
        }
    }))
}

/// The comment carrying `key` in this client's ledger, if any — what a keyed comment
/// checks before it writes, and what it answers when the key is taken (ledger #1178).
///
/// ★ **A comment's key is `ledger:commentKey`, never `ledger:key`.** The two namespaces are
/// kept apart on purpose: the keyed append's guard refuses to file when ANY subject in the
/// graph carries its `ledger:key`, so a comment carrying one would make an append under the
/// same string file nothing and find nothing. One string may name an item and a comment.
///
/// ⚠ A comment's key leaves the live graph when its item is deleted (the comment moves to
/// the graveyard with it), unlike an item's, which stays on the tombstone. A replay naming
/// the deleted item is refused anyway (the item is not found); one naming a different live
/// item would file. Comments have no tombstones, and adding one for a key was not worth it.
pub async fn find_comment_by_key(
    client: &StoreClient<'_, '_>,
    key: &str,
) -> Result<Option<Comment>> {
    let query = format!(
        "SELECT ?c ?item ?body ?author ?created ?authorSource ?committer ?committedAt ?createdSource ?itemRevision ?noteEpoch ?noteHolder ?noteTo ?noteGrant ?questionEpoch ?questionHolder ?questionWaiting ?questionEnded ?answerNote ?answeredBy ?answeredAt ?answerGrant ?answers {DECISION_COLUMNS} WHERE {{ {} }} ORDER BY ?c LIMIT 1",
        client.in_graph(&format!(
            "?c <{key_p}> {key} ; <{type_}> <{class}> ; <{on}> ?item ; <{body}> ?body ; \
             <{created}> ?created .\nOPTIONAL {{ ?c <{author}> ?author }}\n{provenance}\n\
             OPTIONAL {{ ?c <{note_epoch}> ?noteEpoch ; <{note_holder}> ?noteHolder ; \
             <{note_to}> ?noteTo ; <{note_grant}> ?noteGrant }}\n{question}\n{decision}",
            question = question_optional("?c"),
            decision = decision_optional("?c"),
            note_epoch = v::NOTE_EPOCH,
            note_holder = v::NOTE_HOLDER,
            note_to = v::NOTE_TO,
            note_grant = v::NOTE_GRANT,
            provenance = comment_provenance("?c"),
            key_p = v::COMMENT_KEY,
            key = literal(key),
            type_ = v::ext::TYPE,
            class = v::COMMENT_CLASS,
            on = v::ON_ITEM,
            body = v::BODY,
            created = v::ext::CREATED,
            author = v::AUTHOR,
        ))
    );
    let found = client.select(&query).await?.first().and_then(|row| {
        Some(Comment {
            iri: row.get("c")?.value.clone(),
            on_item: row.get("item")?.value.clone(),
            body: row.get("body")?.value.clone(),
            author: row.get("author").map(|b| b.value.clone()),
            created: millis(row.get("created")?.value.as_str())?,
            author_source: row.get("authorSource").map(|b| b.value.clone()),
            committer: row.get("committer").map(|b| b.value.clone()),
            committed_at: row.get("committedAt").and_then(|b| millis(&b.value)),
            created_claimed: row.contains_key("createdSource"),
            rejects: Vec::new(),
            note: note_of(row),
            question: question_of(row),
            answers: answers_of(row),
            decision: decision_of(row),
            checkpoint: None,
            acks: Vec::new(),
            revision: revision_of(row),
        })
    });
    let Some(mut found) = found else {
        return Ok(None);
    };
    found.rejects = load_rejects(client, &found.iri).await?;
    Ok(Some(found))
}

/// The hand-backs one comment rejected, sorted.
pub(crate) async fn load_rejects(
    client: &StoreClient<'_, '_>,
    comment: &str,
) -> Result<Vec<String>> {
    let query = format!(
        "SELECT ?handback WHERE {{ {} }} ORDER BY ?handback",
        client.in_graph(&format!(
            "{} <{}> ?handback",
            sparql::iri(comment, "comment")?,
            v::REJECTS
        ))
    );
    Ok(client
        .select(&query)
        .await?
        .iter()
        .filter_map(|row| Some(row.get("handback")?.value.clone()))
        .collect())
}

/// Add a comment read from a row to the comments before it. A comment that rejected several
/// hand-backs has a row for each, adjacent because the query orders by the comment, and they
/// are one comment.
fn gather_comment(comments: &mut Vec<Comment>, comment: Comment) {
    match comments.last_mut() {
        Some(last) if last.iri == comment.iri => absorb(last, comment),
        _ => comments.push(comment),
    }
}

/// Fold another row's multi-valued fields into the comment it is one more row of.
fn absorb(into: &mut Comment, comment: Comment) {
    into.rejects.extend(comment.rejects);
    into.rejects.sort();
    into.rejects.dedup();
    into.acks.extend(comment.acks);
    into.acks.sort();
    into.acks.dedup();
}

/// One entry a comment, at its first place, after [`gather_comment`] (ledger #5496).
///
/// ★ A comment's rows are adjacent unless it has two values of an order key, `created` or
/// `itemRevision`, which only a write around this ledger's Sink makes: then its rows fall at
/// two places and it was listed twice. It is listed once, where its first row put it, which
/// is the place `comment_page` gives it.
fn merge_scattered(comments: &mut Vec<Comment>) {
    let mut at: HashMap<String, usize> = HashMap::with_capacity(comments.len());
    let mut kept: Vec<Comment> = Vec::with_capacity(comments.len());
    for comment in comments.drain(..) {
        match at.get(&comment.iri) {
            Some(&index) => absorb(&mut kept[index], comment),
            None => {
                at.insert(comment.iri.clone(), kept.len());
                kept.push(comment);
            }
        }
    }
    *comments = kept;
}

/// The numbers of whichever of `iris` are items in this client's ledger — how a link's
/// target is named in the JSON face. An IRI that is not a live item is simply absent.
pub async fn numbers_of(
    client: &StoreClient<'_, '_>,
    iris: &BTreeSet<String>,
) -> Result<BTreeMap<String, i64>> {
    if iris.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut numbers = BTreeMap::new();
    // In lists under the store's bound (ledger #1423): see `VALUES_BUDGET`.
    for values in values_lists(iris)? {
        let query = format!(
            "SELECT ?i ?n WHERE {{ {} }}",
            client.in_graph(&format!(
                "VALUES ?i {{ {values} }}\n?i <{}> <{}> ; <{}> ?n .",
                v::ext::TYPE,
                v::ITEM_CLASS,
                v::NUMBER
            ))
        );
        numbers.extend(
            client
                .select(&query)
                .await?
                .iter()
                .filter_map(|row| Some((row.get("i")?.value.clone(), row.get("n")?.as_i64()?))),
        );
    }
    Ok(numbers)
}

/// The comments on several items at once, each item's oldest first (ties broken by the
/// comment's IRI, whose id is time-ordered) — one query for a whole page of the JSON face.
pub async fn load_comments_for(
    client: &StoreClient<'_, '_>,
    items: &[String],
) -> Result<BTreeMap<String, Vec<Comment>>> {
    let mut by_item: BTreeMap<String, Vec<Comment>> = BTreeMap::new();
    if items.is_empty() {
        return Ok(by_item);
    }
    // In lists under the store's bound (ledger #1423): see `VALUES_BUDGET`. An item's comments
    // are all in its own list's answer, so each item's order is that answer's order.
    let mut rows = Vec::new();
    for values in values_lists(items)? {
        let query = format!(
            "SELECT ?item ?comment ?body ?author ?created ?authorSource ?committer ?committedAt ?createdSource ?itemRevision ?rejects ?noteEpoch ?noteHolder ?noteTo ?noteGrant ?acks ?questionEpoch ?questionHolder ?questionWaiting ?questionEnded ?answerNote ?answeredBy ?answeredAt ?answerGrant ?answers {DECISION_COLUMNS} WHERE {{ {} }} ORDER BY {order}",
            client.in_graph(&format!(
                "VALUES ?item {{ {values} }}\n\
                 ?comment <{on_item}> ?item ;\n  <{body}> ?body ;\n  <{created}> ?created .\n\
                 OPTIONAL {{ ?comment <{author}> ?author }}\n{provenance}\n\
                 OPTIONAL {{ ?comment <{rejects}> ?rejects }}\n{note}\n{decision}",
                note = note_optional("?comment"),
                decision = decision_optional("?comment"),
                provenance = comment_provenance("?comment"),
                rejects = v::REJECTS,
                on_item = v::ON_ITEM,
                body = v::BODY,
                created = v::ext::CREATED,
                author = v::AUTHOR,
            )),
            order = commit_order("?comment"),
        );
        rows.extend(client.select(&query).await?);
    }
    for row in rows {
        let Some(comment) = comment_on_item(&row) else {
            continue;
        };
        let comments = by_item.entry(comment.on_item.clone()).or_default();
        gather_comment(comments, comment);
    }
    for comments in by_item.values_mut() {
        merge_scattered(comments);
    }
    // ★ The page's checkpoints in one read (ledger #5456), not one per item.
    let mut checkpoints = load_checkpoints_for(client, items).await?;
    for comment in by_item.values_mut().flatten() {
        comment.checkpoint = checkpoints.remove(&comment.iri);
    }
    Ok(by_item)
}

/// One row of [`load_comments_for`] or [`load_last_comments_for`], as a comment.
fn comment_on_item(row: &sparql::Row) -> Option<Comment> {
    Some(Comment {
        iri: row.get("comment")?.value.clone(),
        on_item: row.get("item")?.value.clone(),
        body: row.get("body")?.value.clone(),
        author: row.get("author").map(|b| b.value.clone()),
        created: millis(row.get("created")?.value.as_str())?,
        author_source: row.get("authorSource").map(|b| b.value.clone()),
        committer: row.get("committer").map(|b| b.value.clone()),
        committed_at: row.get("committedAt").and_then(|b| millis(&b.value)),
        created_claimed: row.contains_key("createdSource"),
        rejects: row
            .get("rejects")
            .map(|b| b.value.clone())
            .into_iter()
            .collect(),
        note: note_of(row),
        question: question_of(row),
        answers: answers_of(row),
        decision: decision_of(row),
        checkpoint: None,
        acks: acks_of(row),
        revision: revision_of(row),
    })
}

/// The most recent comment on each of several items, and whether the item has any other —
/// `comments=last` on `items` and `next` (ledger #3781). One query for a whole page.
///
/// ★ **The most recent is the last committed** (ledger #4199): the comment with the item's
/// highest `ledger:itemRevision`, so a later write from a host whose clock runs slow is still
/// the last. An item none of whose comments has a revision (all written before ledger #4199)
/// falls back to the legacy pick below, which is approximate.
///
/// ★ **Bounded in the query, not after it**: the latest comment per item is chosen by two
/// grouped sub-selects — the item's latest `dcterms:created` (and how many comments it has),
/// then the greatest comment IRI at that time, which is the order [`load_comments_for`]
/// lists in — and only that comment's fields are read. ⚠ Not a correlated `FILTER NOT
/// EXISTS { a later comment }`, which says the same thing: this store evaluated it once per
/// candidate over every comment, and 200 items with five comments each took over a second,
/// sixty times the full read. An item with no comments is absent from the answer.
pub async fn load_last_comments_for(
    client: &StoreClient<'_, '_>,
    items: &[String],
) -> Result<BTreeMap<String, (Comment, bool)>> {
    let mut by_item: BTreeMap<String, (Vec<Comment>, bool)> = BTreeMap::new();
    if items.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut rows = Vec::new();
    for values in values_lists(items)? {
        let query = format!(
            "SELECT ?item ?comment ?body ?author ?created ?authorSource ?committer ?committedAt ?createdSource ?itemRevision ?rejects ?noteEpoch ?noteHolder ?noteTo ?noteGrant ?acks ?questionEpoch ?questionHolder ?questionWaiting ?questionEnded ?answerNote ?answeredBy ?answeredAt ?answerGrant ?answers ?count ?isCheckpoint {DECISION_COLUMNS} WHERE {{ {} }} ORDER BY ?item ?comment",
            client.in_graph(&format!(
                "{{ SELECT ?item ?count ?top (MAX(STR(?atLatest)) AS ?latest) WHERE {{\n\
                 {{ SELECT ?item (MAX(?stamp) AS ?created) (MAX(?revision) AS ?top) \
                 (COUNT(DISTINCT ?any) AS ?count) \
                 WHERE {{ VALUES ?item {{ {values} }}\n\
                 ?any <{on_item}> ?item ; <{body}> ?anyBody ; <{created}> ?stamp . \
                 OPTIONAL {{ ?any <{item_revision}> ?revision }} }} \
                 GROUP BY ?item }}\n\
                 ?atLatest <{on_item}> ?item ; <{body}> ?latestBody ; <{created}> ?created . \
                 }} GROUP BY ?item ?count ?top ?created }}\n\
                 OPTIONAL {{ ?revised <{on_item}> ?item ; <{body}> ?revisedBody ; \
                 <{item_revision}> ?top }}\n\
                 BIND(COALESCE(?revised, IRI(?latest)) AS ?comment)\n\
                 ?comment <{on_item}> ?item ;\n  <{body}> ?body ;\n  <{created}> ?created .\n\
                 OPTIONAL {{ ?comment <{author}> ?author }}\n{provenance}\n\
                 OPTIONAL {{ ?comment <{rejects}> ?rejects }}\n{note}\n{decision}\n\
                 OPTIONAL {{ ?comment <{type_}> <{checkpoint}> BIND(true AS ?isCheckpoint) }}",
                note = note_optional("?comment"),
                decision = decision_optional("?comment"),
                provenance = comment_provenance("?comment"),
                rejects = v::REJECTS,
                on_item = v::ON_ITEM,
                body = v::BODY,
                created = v::ext::CREATED,
                author = v::AUTHOR,
                item_revision = v::ITEM_REVISION,
                type_ = v::ext::TYPE,
                checkpoint = v::CHECKPOINT_CLASS,
            ))
        );
        rows.extend(client.select(&query).await?);
    }
    let mut is_checkpoint = BTreeSet::new();
    for row in rows {
        let more = row
            .get("count")
            .and_then(|b| b.value.parse::<u64>().ok())
            .is_some_and(|n| n > 1);
        let Some(comment) = comment_on_item(&row) else {
            continue;
        };
        if row.contains_key("isCheckpoint") {
            is_checkpoint.insert(comment.iri.clone());
        }
        let (comments, any_more) = by_item.entry(comment.on_item.clone()).or_default();
        *any_more |= more;
        gather_comment(comments, comment);
    }
    // ★ The checkpoints among the page's last comments in one read (ledger #5456): only the
    // items whose last comment is a checkpoint are asked, none when no last comment is one.
    let mut lasts: BTreeMap<String, (Comment, bool)> = by_item
        .into_iter()
        .filter_map(|(item, (mut comments, more))| {
            // One comment per item, unless two shared a stamp AND an IRI, which they cannot;
            // keep the last in list order whatever happens.
            let more = more || comments.len() > 1;
            comments.pop().map(|last| (item, (last, more)))
        })
        .collect();
    let checkpointed: Vec<String> = lasts
        .iter()
        .filter(|(_, (last, _))| is_checkpoint.contains(&last.iri))
        .map(|(item, _)| item.clone())
        .collect();
    let mut checkpoints = load_checkpoints_for(client, &checkpointed).await?;
    for (last, _) in lasts.values_mut() {
        last.checkpoint = checkpoints.remove(&last.iri);
    }
    Ok(lasts)
}

/// Resolve `{id}` — a short number (`12`, `#12`, `acme#12`) or an opaque id (`01k5…`) —
/// to an item IRI **in this client's ledger**. All the forms are accepted because a human
/// types the number and a machine carries the IRI, and refusing the human form would make
/// the resource unusable from the REPL.
///
/// ⚠ **A number qualified with another ledger's name is refused, not looked up.**
/// Numbers restart per ledger, so `acme#12` and `#12` are different items; silently
/// resolving `acme#12` inside the default ledger would act on the wrong one, which is the
/// worst available answer.
pub async fn resolve_id(client: &StoreClient<'_, '_>, id: &str) -> Result<String> {
    let ledger = client.ledger();
    if let Some(key) = id.strip_prefix(KEY_PREFIX) {
        let key = parse_key(key)?;
        return match find_by_key(client, &key).await? {
            Some(Keyed {
                item,
                tombstone: None,
                ..
            }) => Ok(item),
            Some(Keyed {
                number,
                tombstone: Some(tombstone),
                ..
            }) => Err(Error::NotFound(format!(
                "{} (key `{key}`) was deleted: its tombstone is `{tombstone}` and its content, \
                 unless purged, is in `{}`. The key stays taken",
                ledger.number(number),
                ledger.deleted_graph()
            ))),
            None => Err(Error::NotFound(format!(
                "no ledger item with the key `{key}` in `{}`",
                ledger.name()
            ))),
        };
    }
    // An alias, `{scheme}:{value}` or the alias's IRI (ledger #2828), ahead of the number:
    // `gh:acme/web#12` would otherwise read as `#12` of a ledger called `gh:acme/web`.
    if let Some(item) = crate::alias::resolve(client, id).await? {
        return Ok(item);
    }
    if let Some(number) = number_in(ledger, id)? {
        // ⚠ **An ITEM with that number.** A tombstone carries its item's number too, so
        // the bare pattern resolved a deleted item's number to its tombstone, and the
        // answer was "no ledger item at `…:tombstone:…`" — a NotFound naming a subject
        // nobody asked for.
        let query = format!(
            "SELECT ?item WHERE {{ {} }} ORDER BY ?item LIMIT 1",
            client.in_graph(&format!(
                "?item <{}> <{}> ; <{}> {} .",
                v::ext::TYPE,
                v::ITEM_CLASS,
                v::NUMBER,
                sparql::integer(number)
            ))
        );
        if let Some(found) = client
            .select(&query)
            .await?
            .first()
            .and_then(|row| row.get("item"))
        {
            return Ok(found.value.clone());
        }
        return Err(Error::NotFound(
            match find_tombstone(client, &number.to_string()).await? {
                Some(tombstone) => format!(
                    "{} was deleted: its tombstone is `{}` and its content, unless purged, \
                     is in `{}`",
                    ledger.number(number),
                    tombstone.iri,
                    ledger.deleted_graph()
                ),
                None => format!("no ledger item {}", ledger.number(number)),
            },
        ));
    }
    Ok(ledger.item(id))
}

/// A deleted item's tombstone, as the live graph holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tombstone {
    /// The tombstone's own IRI.
    pub iri: String,
    /// The IRI of the item it stands for.
    pub item: String,
    /// The item's number.
    pub number: i64,
}

/// Find the tombstone a delete left for `reference` — a number, an opaque id, or an item
/// IRI in either spelling — in this client's ledger, or `None` when nothing by that name
/// was ever deleted here.
///
/// ★ The tombstone is the only thing a deleted item leaves in the live graph, and it
/// carries both of the item's names (its number and its IRI), so it is how a resource
/// reaches an item that no longer resolves. `purge` is the reader: a secret pasted into an
/// item and then deleted is still in the graveyard, and the tombstone is how purge finds it.
pub async fn find_tombstone(
    client: &StoreClient<'_, '_>,
    reference: &str,
) -> Result<Option<Tombstone>> {
    let ledger = client.ledger();
    let pattern = if let Some((other, iri)) = Ledger::item_iri(reference) {
        if &other != ledger {
            return Ok(None);
        }
        // The id position may hold a number (`urn:iki:ledger:item:3` resolves as #3), so
        // it is read the way `resolve_id` reads it.
        // `split_once`, not `rsplit_once`: the ledger name cannot contain `:item:` (`item`
        // is reserved and a name has no `:`), but a key after it can.
        let tail = iri.split_once(":item:").map(|(_, t)| t).unwrap_or_default();
        if let Some(key) = tail.strip_prefix(KEY_PREFIX) {
            format!("?t <{}> {} .", v::KEY, literal(&parse_key(key)?))
        } else {
            match number_in(ledger, tail)? {
                Some(number) => format!("?t <{}> {} .", v::NUMBER, sparql::integer(number)),
                None => format!("?t <{}> {} .", v::DELETED_ITEM, sparql::iri(&iri, "item")?),
            }
        }
    } else if reference.starts_with("urn:") {
        // Not a ledger item IRI at all, so nothing here was ever deleted under it.
        return Ok(None);
    } else if let Some(key) = reference.strip_prefix(KEY_PREFIX) {
        format!("?t <{}> {} .", v::KEY, literal(&parse_key(key)?))
    } else if let Some(number) = number_in(ledger, reference)? {
        format!("?t <{}> {} .", v::NUMBER, sparql::integer(number))
    } else {
        format!(
            "?t <{}> {} .",
            v::DELETED_ITEM,
            sparql::iri(&ledger.item(reference), "item")?
        )
    };
    let query = format!(
        "SELECT ?t ?item ?number WHERE {{ {} }} ORDER BY ?t LIMIT 1",
        client.in_graph(&format!(
            "?t <{type_}> <{class}> ; <{deleted}> ?item ; <{number}> ?number .\n{pattern}",
            type_ = v::ext::TYPE,
            class = v::TOMBSTONE_CLASS,
            deleted = v::DELETED_ITEM,
            number = v::NUMBER,
        ))
    );
    Ok(client.select(&query).await?.first().and_then(|row| {
        Some(Tombstone {
            iri: row.get("t")?.value.clone(),
            item: row.get("item")?.value.clone(),
            number: row.get("number")?.as_i64()?,
        })
    }))
}

/// Load an item's comments, oldest first — a log is read forwards.
///
/// ★ **Ties on the stamp break on the comment's IRI, which is mint order** (ledger #813). A
/// bulk importer files comments back to back, and two in one millisecond carry one
/// `dcterms:created`; ordered by the stamp alone they came back in whatever order the
/// evaluator produced (twenty in one millisecond listed exactly reversed). The id after the
/// millisecond is the ledger's mint SEQUENCE plus that ledger's nonce in this process (see
/// `mint_id` in `endpoints.rs`), so ids one process mints for one ledger in one millisecond
/// sort in the order they were minted, and a store has one writer process. ⚠ Two limits,
/// both stated rather than hidden: ids minted by two processes (or two ledgers, merged) in
/// one millisecond sort by their nonces, and a
/// sequence that wraps past `u64::MAX` (once in 2^64 mints) sorts its two sides backwards.
/// Either way the order is deterministic, which is what a listing owes its reader.
/// `load_comments_for` breaks the tie the same way.
pub async fn load_comments(client: &StoreClient<'_, '_>, item: &str) -> Result<Vec<Comment>> {
    load_comments_after(client, item, None).await
}

/// Apply the revision cutoff in the store so polling does not transfer earlier bodies.
pub(crate) async fn load_comments_after(
    client: &StoreClient<'_, '_>,
    item: &str,
    after: Option<u64>,
) -> Result<Vec<Comment>> {
    load_comments_among(client, item, None, after).await
}

/// [`load_comments`], over only the comments `among` names when it is `Some` — a page's
/// comments (ledger #5496), whose fields, text and checkpoints included, are read for them
/// alone.
async fn load_comments_among(
    client: &StoreClient<'_, '_>,
    item: &str,
    among: Option<&[String]>,
    after: Option<u64>,
) -> Result<Vec<Comment>> {
    let cutoff = after
        .map(|r| format!("FILTER(?itemRevision > {r})"))
        .unwrap_or_default();
    let values = among
        .map(|among| {
            among
                .iter()
                .map(|iri| sparql::iri(iri, "comment"))
                .collect::<Result<Vec<_>>>()
                .map(|v| v.join(" "))
        })
        .transpose()?;
    let query = format!(
        "SELECT ?comment ?body ?author ?created ?authorSource ?committer ?committedAt ?createdSource ?itemRevision ?rejects ?noteEpoch ?noteHolder ?noteTo ?noteGrant ?acks ?questionEpoch ?questionHolder ?questionWaiting ?questionEnded ?answerNote ?answeredBy ?answeredAt ?answerGrant ?answers {DECISION_COLUMNS} WHERE {{ {} }} ORDER BY {order}",
        client.in_graph(&format!(
            "{among}{cutoff} ?comment <{on_item}> {subject} ;\n  <{body}> ?body ;\n  <{created}> ?created .\n\
             OPTIONAL {{ ?comment <{author}> ?author }}\n{provenance}\n\
             OPTIONAL {{ ?comment <{rejects}> ?rejects }}\n{note}\n{decision}",
            among = values
                .as_ref()
                .map(|values| format!("VALUES ?comment {{ {values} }}\n"))
                .unwrap_or_default(),
            note = note_optional("?comment"),
            decision = decision_optional("?comment"),
            provenance = comment_provenance("?comment"),
            rejects = v::REJECTS,
            on_item = v::ON_ITEM,
            subject = sparql::iri(item, "item")?,
            body = v::BODY,
            created = v::ext::CREATED,
            author = v::AUTHOR,
        )),
        order = commit_order("?comment"),
    );
    let rows = client.select(&query).await?;
    let found = rows.iter().filter_map(|row| {
        if after.is_some_and(|r| revision_of(row) <= Some(r)) {
            return None;
        }
        Some(Comment {
            iri: row.get("comment")?.value.clone(),
            on_item: item.to_string(),
            body: row.get("body")?.value.clone(),
            author: row.get("author").map(|b| b.value.clone()),
            created: millis(row.get("created")?.value.as_str())?,
            author_source: row.get("authorSource").map(|b| b.value.clone()),
            committer: row.get("committer").map(|b| b.value.clone()),
            committed_at: row.get("committedAt").and_then(|b| millis(&b.value)),
            created_claimed: row.contains_key("createdSource"),
            rejects: row
                .get("rejects")
                .map(|b| b.value.clone())
                .into_iter()
                .collect(),
            note: note_of(row),
            question: question_of(row),
            answers: answers_of(row),
            decision: decision_of(row),
            checkpoint: None,
            acks: acks_of(row),
            revision: revision_of(row),
        })
    });
    let mut comments = Vec::new();
    for comment in found {
        gather_comment(&mut comments, comment);
    }
    merge_scattered(&mut comments);
    attach_checkpoints(client, item, among, &mut comments).await?;
    Ok(comments)
}

/// One page of an item's comments, newest first (ledger #5496): `comment` with `before=`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentPage {
    /// Every comment on the item, not only this page's.
    pub total: u64,
    /// This page's comments, newest first.
    pub comments: Vec<Comment>,
    /// The `before` of the next page: the IRI of this page's oldest comment, when older ones
    /// remain; `None` at the end.
    pub next: Option<String>,
}

/// A page of `item`'s comments: at most `limit` of them, newest first, older than `before`
/// when it is given, ending before the comment whose `size` would take the page past
/// `max_bytes` but always holding one.
///
/// ★ **The one order, reversed, cut in Rust** (ledger #5496). One read takes the ordered keys
/// of the item's comments (`commit_order`, the item's own `ORDER BY`), projecting no text. Rust
/// reduces them to one entry a comment exactly as the item's own read does: a row whose
/// `created` cannot be read is no comment, and a comment's place is its first row. So a
/// comment with two bodies, two stamps or two revisions is one entry, a comment the item's
/// read leaves out is left out here and never counted, and `total` is that list's length,
/// from the same read. `before` is a position in that list, so a comment written while
/// somebody pages is newer than every cursor: none repeats and none is skipped, and there is
/// no second statement of the order to disagree with the first.
///
/// ★ **The page is chosen before any text is read.** Only the chosen comments' fields and
/// checkpoints are read (`load_comments_among`), so an item whose comments hold megabytes
/// answers a page in the time its keys take to sort. Their lengths come first, and they are
/// loaded newest first, a little at a time, only as many as can fill the page, so the load
/// stays under the store's answer bound however large the comments are. A comment over that
/// bound alone, or keys over it (about 54,000 comments at 16 MiB), are refused by name.
///
/// `size` is a comment's cost against `max_bytes`; the JSON face passes the bytes it writes
/// for the comment, so the answer is bounded. `next` is the last comment chosen, or the last
/// one kept when the byte limit ended the page earlier.
///
/// `before` naming no comment of `item` (another item's, or none) is refused; an item no
/// longer there (deleted between two reads) is not found, never an empty page.
pub async fn comment_page(
    client: &StoreClient<'_, '_>,
    item: &str,
    before: Option<&str>,
    limit: usize,
    max_bytes: u64,
    size: impl Fn(&Comment) -> u64,
) -> Result<CommentPage> {
    let subject = sparql::iri(item, "item")?;
    let rows = client
        .select(&format!(
            "SELECT ?comment ?created ?itemRevision WHERE {{ {} }} ORDER BY {}",
            client.in_graph(&format!(
                "?comment <{}> {subject} ; <{}> ?created .\n\
                 FILTER EXISTS {{ ?comment <{}> ?body }}\n\
                 OPTIONAL {{ ?comment <{}> ?itemRevision }}",
                v::ON_ITEM,
                v::ext::CREATED,
                v::BODY,
                v::ITEM_REVISION
            )),
            commit_order("?comment"),
        ))
        .await
        .map_err(|error| {
            if !answer_too_large(&error) {
                return error;
            }
            Error::InvalidArgument {
                name: "item".to_string(),
                detail: format!(
                    "`{item}` has too many comments to page here: the list of its comments \
                     alone is larger than this store answers (about 54,000 comments under \
                     the store's default bound of 16 MiB). Nothing was read"
                ),
            }
        })?;
    // One entry a comment, at its first readable row: the item's own read, reduced.
    let mut seen = BTreeSet::new();
    let mut order: Vec<String> = Vec::new();
    for row in &rows {
        let (Some(comment), Some(created)) = (row.get("comment"), row.get("created")) else {
            continue;
        };
        if millis(&created.value).is_some() && seen.insert(comment.value.as_str()) {
            order.push(comment.value.clone());
        }
    }
    let total = order.len() as u64;
    let older = match before {
        None => &order[..],
        Some(before) => match order.iter().position(|c| c == before) {
            Some(at) => &order[..at],
            None => {
                if !item_is_here(client, &subject).await? {
                    return Err(gone(item));
                }
                return Err(Error::InvalidArgument {
                    name: "before".to_string(),
                    detail: format!(
                        "`{before}` is not a comment on `{item}`: `before` takes the IRI of \
                         one of this item's comments, the `next` of the page before"
                    ),
                });
            }
        },
    };
    let chosen: Vec<String> = older.iter().rev().take(limit).cloned().collect();
    let more = older.len() > limit;
    // ★ The lengths first, then only what can fill the page (ledger #5496). A page's
    // comments in one SELECT passed the store's answer bound (16 MiB by default) with twenty
    // comments of 900 KB, though the page holds one. A body's length in characters is a lower
    // bound on what any face writes for the comment, so a comment the lengths put past
    // `max_bytes` is never loaded: the page ends before it, the cut it always had.
    let lengths = body_lengths(client, &chosen).await?;
    let mut comments: Vec<Comment> = Vec::new();
    let mut bytes = 0u64;
    let mut next = more.then(|| chosen.last().cloned()).flatten();
    let mut at = 0;
    let mut one_at_a_time = false;
    // A chosen comment that is no longer there: deleted alone, or with its item.
    let mut missing = chosen.is_empty();
    'page: while at < chosen.len() {
        let mut batch: Vec<String> = Vec::new();
        let mut least = 0u64;
        for iri in &chosen[at..] {
            let length = lengths.get(iri).copied().unwrap_or(0);
            let first = comments.is_empty() && batch.is_empty();
            if !first && bytes.saturating_add(least).saturating_add(length) > max_bytes {
                break;
            }
            if !batch.is_empty() && (one_at_a_time || least.saturating_add(length) > LOAD_CHARS) {
                break;
            }
            least = least.saturating_add(length);
            batch.push(iri.clone());
        }
        if batch.is_empty() {
            // The lengths alone rule the next comment out.
            next = comments.last().map(|c| c.iri.clone());
            break;
        }
        let loaded = match load_comments_among(client, item, Some(&batch), None).await {
            Ok(loaded) => loaded,
            Err(error) if answer_too_large(&error) && batch.len() > 1 => {
                one_at_a_time = true;
                continue;
            }
            Err(error) if answer_too_large(&error) => {
                return Err(Error::InvalidArgument {
                    name: "item".to_string(),
                    detail: format!(
                        "the comment `{}` on `{item}` is too large to read here: it alone is \
                         larger than this store answers. Nothing was read",
                        batch[0]
                    ),
                })
            }
            Err(error) => return Err(error),
        };
        at += batch.len();
        let mut by_iri: BTreeMap<String, Comment> = BTreeMap::new();
        for comment in loaded {
            by_iri.entry(comment.iri.clone()).or_insert(comment);
        }
        for iri in &batch {
            // A comment deleted between the two reads is simply not on the page.
            let Some(comment) = by_iri.remove(iri) else {
                missing = true;
                continue;
            };
            let cost = size(&comment);
            if !comments.is_empty() && bytes.saturating_add(cost) > max_bytes {
                next = comments.last().map(|c| c.iri.clone());
                break 'page;
            }
            bytes = bytes.saturating_add(cost);
            comments.push(comment);
        }
    }
    // ★ Whenever one is gone, not only when all are: an item deleted between two loads of one
    // page is not found, never a page that stops early.
    if missing && !item_is_here(client, &subject).await? {
        return Err(gone(item));
    }
    Ok(CommentPage {
        total,
        comments,
        next,
    })
}

/// The most characters of comment text one load of a page asks for, past its first comment
/// (ledger #5496): far under the store's 16 MiB answer even when every character takes four
/// bytes and the answer escapes some of them.
const LOAD_CHARS: u64 = 2 * 1024 * 1024;

/// Whether `error` is the store's refusal of an answer over its bound (`too_large`, which
/// names `query`, an argument a page's caller never sent).
fn answer_too_large(error: &Error) -> bool {
    matches!(error, Error::InvalidArgument { name, .. } if name == "query")
}

/// The length in characters of each of `comments`' text, read without the text (ledger
/// #5496). A comment with two bodies counts its shorter one: a lower bound either way.
async fn body_lengths(
    client: &StoreClient<'_, '_>,
    comments: &[String],
) -> Result<BTreeMap<String, u64>> {
    if comments.is_empty() {
        return Ok(BTreeMap::new());
    }
    let values = comments
        .iter()
        .map(|iri| sparql::iri(iri, "comment"))
        .collect::<Result<Vec<_>>>()?
        .join(" ");
    let rows = client
        .select(&format!(
            "SELECT ?comment (MIN(STRLEN(?body)) AS ?length) WHERE {{ {} }} GROUP BY ?comment",
            client.in_graph(&format!(
                "VALUES ?comment {{ {values} }}\n?comment <{}> ?body .",
                v::BODY
            )),
        ))
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            Some((
                row.get("comment")?.value.clone(),
                row.get("length")?.value.parse().ok()?,
            ))
        })
        .collect())
}

/// Whether `subject` (an item, as a SPARQL term) is a live item of this client's ledger.
async fn item_is_here(client: &StoreClient<'_, '_>, subject: &str) -> Result<bool> {
    client
        .ask(&format!(
            "ASK {{ {} }}",
            client.in_graph(&format!(
                "{subject} <{}> <{}> .",
                v::ext::TYPE,
                v::ITEM_CLASS
            ))
        ))
        .await
}

/// An item that was there when a page began and is not now.
fn gone(item: &str) -> Error {
    Error::NotFound(format!(
        "no ledger item `{item}`: it was deleted while its comments were read. Nothing \
         was read"
    ))
}

/// The OPTIONALs that read a comment's committer, its author's source and a claimed
/// `created` (ledger #2827), over the comment variable `var`.
fn comment_provenance(var: &str) -> String {
    format!(
        "OPTIONAL {{ {var} <{}> ?authorSource }}\n\
         OPTIONAL {{ {var} <{}> ?committer }}\n\
         OPTIONAL {{ {var} <{}> ?committedAt }}\n\
         OPTIONAL {{ {var} <{}> ?createdSource }}\n\
         OPTIONAL {{ {var} <{}> ?itemRevision }}",
        v::AUTHOR_SOURCE,
        v::COMMITTER,
        v::COMMITTED_AT,
        v::CREATED_SOURCE,
        v::ITEM_REVISION
    )
}

/// A row's `?itemRevision` (ledger #4199), when the record has one.
pub(crate) fn revision_of(row: &sparql::Row) -> Option<u64> {
    row.get("itemRevision")?.value.parse().ok()
}

/// The `ORDER BY` keys of an item's commit order (ledger #4199), over a record variable `var`
/// whose `?itemRevision` and `?created` are bound as [`comment_provenance`] binds them: records
/// with no revision first (`BOUND` is false), in the legacy order, created then IRI, which is
/// approximate; then every record with one, by revision. A legacy record was committed before
/// any revision was allocated on its item, so the two groups keep commit order between them.
pub(crate) fn commit_order(var: &str) -> String {
    format!("(BOUND(?itemRevision)) ?itemRevision ?created {var}")
}

/// Fill in labels, about, blocks, parent, related and the children for a loaded set.
///
/// One extra query rather than `GROUP_CONCAT` in the first: concatenating multi-valued
/// columns means choosing a separator no value can contain, and a label or an IRI can
/// contain anything.
async fn fill_multivalued(client: &StoreClient<'_, '_>, items: &mut [Item]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    // ★ In lists under the store's bound (ledger #1423; see `VALUES_BUDGET`), and with ONE
    // `VALUES`: the predicates are a `FILTER … IN`, not a second `VALUES ?p`. The store joins
    // two `VALUES` lists with the pattern in time quadratic in the items once they carry links
    // or labels: 4,000 items each `related` to the next took 2.1 s here against 0.1 s (debug
    // build), and that was most of `next`'s time.
    let mut rows = Vec::new();
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for values in values_lists(items.iter().map(|item| item.iri.as_str()))? {
        let query = format!(
            "SELECT ?item ?p ?o WHERE {{ {} }}",
            client.in_graph(&format!(
                "VALUES ?item {{ {values} }}\n?item ?p ?o .\n\
                 FILTER(?p IN (<{}>, <{}>, <{}>, <{}>, <{}>, <{}>))",
                v::LABEL,
                v::ABOUT,
                v::BLOCKS,
                v::PARENT,
                v::RELATED,
                v::CAUSED_BY,
            ))
        );
        rows.extend(client.select(&query).await?);
        // The inbound `parent` edges: the children (ledger #1454). A query of its own, with the
        // same one `VALUES`, because the edge runs the other way; only items count, so a stray
        // `ledger:parent` on some other subject is not a child.
        let query = format!(
            "SELECT ?item ?child WHERE {{ {} }}",
            client.in_graph(&format!(
                "VALUES ?item {{ {values} }}\n?child <{}> ?item ;\n  <{}> <{}> .",
                v::PARENT,
                v::ext::TYPE,
                v::ITEM_CLASS,
            ))
        );
        for row in client.select(&query).await? {
            if let (Some(item), Some(child)) = (row.get("item"), row.get("child")) {
                children
                    .entry(item.value.clone())
                    .or_default()
                    .push(child.value.clone());
            }
        }
    }
    let mut by_item: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for row in rows {
        let (Some(item), Some(p), Some(o)) = (row.get("item"), row.get("p"), row.get("o")) else {
            continue;
        };
        by_item
            .entry(item.value.clone())
            .or_default()
            .push((p.value.clone(), o.value.clone()));
    }
    for item in items.iter_mut() {
        if let Some(mut found) = children.remove(&item.iri) {
            found.sort();
            found.dedup();
            item.children = found;
        }
        let Some(pairs) = by_item.get(&item.iri) else {
            continue;
        };
        for (predicate, object) in pairs {
            match predicate.as_str() {
                p if p == v::LABEL => item.labels.push(object.clone()),
                p if p == v::ABOUT => item.about.push(object.clone()),
                p if p == v::BLOCKS => item.blocks.push(object.clone()),
                p if p == v::PARENT => item.parents.push(object.clone()),
                p if p == v::RELATED => item.related.push(object.clone()),
                p if p == v::CAUSED_BY => item.caused_by.push(object.clone()),
                _ => {}
            }
        }
        item.labels.sort();
        item.about.sort();
        item.blocks.sort();
        item.parents.sort();
        item.related.sort();
        item.caused_by.sort();
    }
    Ok(())
}

/// The recency the item queries order by: `dcterms:modified`, or `dcterms:created` standing
/// in for it — the rule [`items_from_rows`] applies, in SPARQL, so a `LIMIT` keeps the
/// same items the reader would. A subject with neither readable sorts last (unbound sorts
/// first ascending, so last under `DESC`).
///
/// ⚠ The two parsers are the store's `xsd:dateTime` cast here and [`millis`] in Rust, and
/// they can disagree at the edges (`24:00:00`, a year past 9999). The only consequence is
/// where such an item sits relative to a `LIMIT`; the rows are re-sorted by the Rust
/// reading afterwards.
const RECENCY: &str = "COALESCE(<http://www.w3.org/2001/XMLSchema#dateTime>(?modified), \
                       <http://www.w3.org/2001/XMLSchema#dateTime>(?created))";

/// The rows of an item query → [`Item`]s, one per subject, most recently modified first.
///
/// ★ **Grouped by subject, because the timestamps are OPTIONAL.** A hand edit can leave a
/// property with two values (an `INSERT` with no `DELETE`), and every value is a row.
/// Until 0.4.2 each row became an item, so two readable `dcterms:modified` listed the item
/// twice, and an unreadable one beside a readable one listed it once by luck. Now the
/// rows of one subject are ONE item: the latest readable `modified`, the earliest readable
/// `created`, and every value the reader could not use named in [`Item::defects`].
fn items_from_rows(rows: &[Row]) -> Vec<Item> {
    let mut order: Vec<&str> = Vec::new();
    let mut groups: HashMap<&str, Vec<&Row>> = HashMap::new();
    for row in rows {
        let Some(iri) = row.get("item") else { continue };
        groups
            .entry(iri.value.as_str())
            .or_insert_with(|| {
                order.push(iri.value.as_str());
                Vec::new()
            })
            .push(row);
    }
    let mut items: Vec<Item> = order
        .iter()
        .filter_map(|iri| item_from_rows(&groups[iri]))
        .collect();
    // Match the page query, including an IRI tie-break for duplicate numbers.
    sort_items_newest_first(&mut items);
    items
}

/// The order of an item query: most recently modified first, then the higher number, then the
/// IRI. Reads made in parts (one per `VALUES` list, or admitted items and blockers apart) are
/// merged with it, so the order does not depend on how they were cut.
pub(crate) fn sort_items_newest_first(items: &mut [Item]) {
    items.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then(b.number.cmp(&a.number))
            .then(a.iri.cmp(&b.iri))
    });
}

/// The order and lexical values are shared with the in-update SPARQL check.
/// Use the bindings before conversion to numbers, booleans or short names.
pub(crate) const DIGEST_FIELDS: [(&str, &str); 6] = [
    ("title", v::ext::TITLE),
    ("body", v::BODY),
    ("priority", v::PRIORITY),
    ("revision", v::REVISION),
    ("status", v::STATUS),
    ("reason", v::CLOSED_REASON),
];
pub(crate) const DIGEST_VERSION: &str = "ledger-digest/1";

/// The claim digest's fields (ledger #5487), in order. See [`claim_digest_of`] for the frame.
pub(crate) const CLAIM_DIGEST_FIELDS: [(&str, &str); 4] = [
    ("holder", v::CLAIMED_BY),
    ("principal", v::CLAIM_PRINCIPAL),
    ("epoch", v::CLAIM_EPOCH),
    ("awaiting", v::AWAITING),
];
pub(crate) const CLAIM_DIGEST_VERSION: &str = "ledger-claim-digest/1";
/// A claim-digest field that counts only while another is bound: the epoch, only while there
/// is a holder. The in-update check reads the same pair, so the read and the update agree.
pub(crate) const CLAIM_DIGEST_COUNTED_WITH: (&str, &str) = ("epoch", "holder");

/// The claim digest of these lexical values (ledger #5487): what a client in another language
/// computes from an item's JSON face to check `claim_digest`, framed exactly as `digest` is.
///
/// The fields, in this order: the holder (`claim.holder`), the principal (`claim.principal`),
/// the claim epoch (`claim.epoch`, in decimal) and what the item awaits (`awaiting` as its IRI:
/// `dispatcher` is urn:iki:ledger:awaiting:dispatcher and `person` is
/// urn:iki:ledger:awaiting:person). The frame is the version string `ledger-claim-digest/1`,
/// then for each field its length in Unicode scalar values, a colon, and the value, an absent
/// field being the empty string. The lease's end is left out, so a renewal does not move it.
///
/// The epoch counts only while somebody holds the item. A release keeps the epoch in the store
/// but the JSON face shows `claim: null`, so an unclaimed item has one claim digest whatever its
/// past, and a client can compute it from what it sees. A new claim still moves it, because a
/// held claim carries its epoch.
///
/// ```
/// use sha2::{Digest, Sha256};
/// // An unclaimed item: every field absent.
/// let framed = "ledger-claim-digest/10:0:0:0:";
/// assert_eq!(
///     format!("sha256:{:x}", Sha256::digest(framed)),
///     ikigai_ledger::model::claim_digest_of(&[None, None, None, None]),
/// );
/// // Claimed and released: the epoch stays in the store but counts for nothing.
/// assert_eq!(
///     ikigai_ledger::model::claim_digest_of(&[None, None, Some("3"), None]),
///     ikigai_ledger::model::claim_digest_of(&[None, None, None, None]),
/// );
/// // A claim at epoch 3.
/// let framed = "ledger-claim-digest/16:worker0:1:30:";
/// assert_eq!(
///     format!("sha256:{:x}", Sha256::digest(framed)),
///     ikigai_ledger::model::claim_digest_of(&[Some("worker"), None, Some("3"), None]),
/// );
/// ```
pub fn claim_digest_of(values: &[Option<&str>; 4]) -> String {
    use sha2::{Digest, Sha256};
    let (counted, with) = CLAIM_DIGEST_COUNTED_WITH;
    let index = |name: &str| CLAIM_DIGEST_FIELDS.iter().position(|(f, _)| *f == name);
    let (counted, with) = (index(counted), index(with));
    let mut hash = Sha256::new();
    hash.update(CLAIM_DIGEST_VERSION);
    for (i, value) in values.iter().enumerate() {
        let value = if Some(i) == counted && with.is_some_and(|w| values[w].is_none()) {
            ""
        } else {
            value.unwrap_or("")
        };
        hash.update(value.chars().count().to_string());
        hash.update(b":");
        hash.update(value);
    }
    format!("sha256:{:x}", hash.finalize())
}

fn item_digest(rows: &[&Row]) -> Option<String> {
    framed_digest(rows, DIGEST_VERSION, &DIGEST_FIELDS)
}

/// Every field must have one value across the rows, the epoch included even without a holder,
/// exactly as the in-update check refuses a doubled field.
fn item_claim_digest(rows: &[&Row]) -> Option<String> {
    let mut values: [Option<&str>; 4] = [None; 4];
    for (i, &(field, _)) in CLAIM_DIGEST_FIELDS.iter().enumerate() {
        let binding = rows.first()?.get(field);
        if rows.iter().skip(1).any(|r| r.get(field) != binding) {
            return None;
        }
        values[i] = binding.map(|b| b.value.as_str());
    }
    Some(claim_digest_of(&values))
}

fn framed_digest(rows: &[&Row], version: &str, fields: &[(&str, &str)]) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(version);
    for &(field, _) in fields {
        let binding = rows.first()?.get(field);
        if rows.iter().skip(1).any(|r| r.get(field) != binding) {
            return None;
        }
        let value = binding.map_or("", |b| b.value.as_str());
        hash.update(value.chars().count().to_string());
        hash.update(b":");
        hash.update(value);
    }
    Some(format!("sha256:{:x}", hash.finalize()))
}

/// One row standing for all of an item's rows: for each variable, the value a subject
/// holding several reads by (ledger #5112), chosen in Rust so that no query's row order
/// decides it.
///
/// - `priority`: the most urgent, the lowest number (0 is the most urgent).
/// - `status`: open when any value is `ledger:open`, as every open-items read selects it.
/// - `number` and `epoch`: the smallest number.
/// - Every other variable: the value that sorts first by its lexical form, then its datatype.
///
/// An item holding one value of each, which every current writer leaves, reads as before.
/// The doctor's `priority-duplicate` lists the items this rule has to decide for priority.
pub(crate) fn chosen_row<'a>(rows: &[&'a Row]) -> Cow<'a, Row> {
    // An item with one value of each field is read from its row as it is, with nothing copied.
    let Some((first, rest)) = rows.split_first() else {
        return Cow::Owned(Row::new());
    };
    let mut chosen = Cow::Borrowed(*first);
    for row in rest {
        for (var, value) in row.iter() {
            let replace = match chosen.get(var) {
                None => true,
                Some(held) => prefer(var, value, held),
            };
            if replace {
                chosen.to_mut().insert(var.clone(), value.clone());
            }
        }
    }
    chosen
}

/// Whether `value` is chosen over `held` for `var` ([`chosen_row`]).
fn prefer(var: &str, value: &sparql::Binding, held: &sparql::Binding) -> bool {
    use std::cmp::Ordering;
    let lexical = || {
        (
            value.value.as_str(),
            value.datatype.as_deref(),
            value.kind.as_str(),
        ) < (
            held.value.as_str(),
            held.datatype.as_deref(),
            held.kind.as_str(),
        )
    };
    match var {
        "status" => match (value.value == v::OPEN, held.value == v::OPEN) {
            (true, false) => true,
            (false, true) => false,
            _ => lexical(),
        },
        "priority" | "number" | "epoch" => match (value.as_i64(), held.as_i64()) {
            (Some(a), Some(b)) if a != b => a.cmp(&b) == Ordering::Less,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            _ => lexical(),
        },
        _ => lexical(),
    }
}

/// One subject's rows → an [`Item`], or `None` when the reader cannot list it: no readable
/// number, or no readable timestamp at all — exactly what [`defects`] reports.
fn item_from_rows(rows: &[&Row]) -> Option<Item> {
    rows.iter()
        .find(|row| row.get("number").and_then(|n| n.as_i64()).is_some())?;
    let chosen = chosen_row(rows);
    let row = chosen.as_ref();
    // Every distinct value of one timestamp across the rows, read or not.
    let read =
        |var: &str, predicate: &'static str, unread: &mut Vec<(&'static str, sparql::Binding)>| {
            let mut parsed = Vec::new();
            for value in rows.iter().filter_map(|row| row.get(var)) {
                match millis(&value.value) {
                    Some(ms) => parsed.push(ms),
                    None if unread.iter().any(|(p, b)| *p == predicate && b == value) => {}
                    None => unread.push((predicate, value.clone())),
                }
            }
            parsed
        };
    let mut unread = Vec::new();
    let created = read("created", v::ext::CREATED, &mut unread)
        .into_iter()
        .min();
    let modified = read("modified", v::ext::MODIFIED, &mut unread)
        .into_iter()
        .max();
    let mut defects: Vec<String> = unread
        .iter()
        .map(|(predicate, value)| unreadable(predicate, &value.value))
        .collect();
    for (predicate, present) in [
        (
            v::ext::CREATED,
            rows.iter().any(|r| r.get("created").is_some()),
        ),
        (
            v::ext::MODIFIED,
            rows.iter().any(|r| r.get("modified").is_some()),
        ),
    ] {
        if !present {
            defects.push(format!("missing {}", short_name(predicate)));
        }
    }
    defects.sort();
    // Every distinct `ledger:state` across the subject's rows: the OPTIONAL multiplies rows
    // when there are several, exactly as a doubled timestamp does.
    let mut state_values: Vec<sparql::Binding> = Vec::new();
    for value in rows.iter().filter_map(|row| row.get("state")) {
        if !state_values.contains(value) {
            state_values.push(value.clone());
        }
    }
    state_values.sort_by(|a, b| a.value.cmp(&b.value));
    let mut states: Vec<String> = state_values
        .iter()
        .map(|b| crate::lifecycle::state_name(&b.value))
        .collect();
    states.sort();
    let committed_at = row.get("committedAt").and_then(|b| millis(&b.value));
    Some(Item {
        iri: row.get("item")?.value.clone(),
        kind: row.get("kind").map(|b| b.value.clone()),
        number: row.get("number")?.as_i64()?,
        title: row.get("title")?.value.clone(),
        digest: item_digest(rows),
        claim_digest: item_claim_digest(rows),
        body: row.get("body").map(|b| b.value.clone()).unwrap_or_default(),
        open: row.get("status")?.value == v::OPEN,
        closed_reason: row
            .get("reason")
            .and_then(|b| v::close_reason_name(&b.value))
            .map(str::to_string),
        priority: row.get("priority").and_then(|b| b.as_i64()),
        deferred: row
            .get("deferred")
            .map(|b| b.value == "true")
            .unwrap_or(false),
        author: row.get("author").map(|b| b.value.clone()),
        revision: row.get("revision").map(|b| b.value.clone()),
        raised: row.get("raised").map(|b| b.value.clone()),
        key: row.get("key").map(|b| b.value.clone()),
        claimed_by: row.get("holder").map(|b| b.value.clone()),
        purpose: row.get("purpose").map(|b| b.value.clone()),
        claim_kind: row
            .get("claimKind")
            .and_then(|b| crate::claim::ClaimKind::from_iri(&b.value))
            .map(|k| k.as_str().to_string()),
        lease: row.get("lease").map(|b| b.value.clone()),
        lease_expires: rows
            .iter()
            .filter_map(|row| row.get("expires"))
            .filter_map(|b| millis(&b.value))
            .max(),
        claim_principal: row.get("principal").map(|b| b.value.clone()),
        claim_epoch: row.get("epoch").and_then(|b| b.value.parse().ok()),
        awaiting: row.get("awaiting").map(|b| b.value.clone()),
        author_source: row.get("authorSource").map(|b| b.value.clone()),
        committer: row.get("committer").map(|b| b.value.clone()),
        committed_at,
        created_claimed: row.contains_key("createdSource"),
        // ★ A claimed `modified` holds while `modified` is still the date last claimed
        // (`ledger:claimedModified`, ledger #2932): an undated write stamps the kernel's time
        // over it, which is not claimed. Until 0.18.0 the read compared `modified` with the
        // filing's commit instead, so a date claimed after that commit read as not claimed.
        // An item written before 0.18.0 has no `claimedModified`, and its only claim is the
        // filing's, earlier than its commit, so that reading stands for it.
        modified_claimed: row.contains_key("modifiedSource")
            && match (
                modified,
                row.get("claimedModified").and_then(|b| millis(&b.value)),
            ) {
                (Some(m), Some(claimed)) => m == claimed,
                (Some(m), None) => committed_at.is_some_and(|c| m < c),
                _ => false,
            },
        // ★ Only while closed, and only the stored date: no other date stands in (ledger
        // #5285). An unreadable value reads as none.
        closed_at: if row.get("status")?.value == v::OPEN {
            None
        } else {
            rows.iter()
                .filter_map(|row| row.get("closedAt"))
                .filter_map(|b| millis(&b.value))
                .max()
        },
        closed_at_claimed: row.get("status")?.value != v::OPEN
            && rows.iter().any(|row| {
                row.get("closedAtSource")
                    .is_some_and(|b| b.value == crate::attribution::IMPORT)
            }),
        // Each stands in for the other: created ≤ modified, so a missing `created` is at
        // most the `modified`, and a missing `modified` is at least the `created`. Neither
        // is invented, and with neither readable there is no true time to show.
        created: created.or(modified)?,
        modified: modified.or(created)?,
        labels: Vec::new(),
        about: Vec::new(),
        blocks: Vec::new(),
        parents: Vec::new(),
        children: Vec::new(),
        related: Vec::new(),
        caused_by: Vec::new(),
        mirrored: Vec::new(),
        defects,
        states,
        state_values,
        unread,
        read: (created.is_some(), modified.is_some()),
    })
}

/// An `xsd:dateTime` lexical form → milliseconds since the epoch.
///
/// ⚠ **Tolerant on purpose, and this cost a debugging session.** This module writes
/// `2026-09-13T00:00:00.000Z`, but what comes back out of the store is whatever the SPARQL
/// engine's canonical form is — oxigraph drops a zero fraction, so the value READ is
/// `2026-09-13T00:00:00Z`. A parser that insisted on the form it wrote returned `None`,
/// `item_from_row` dropped the row, and every newly filed item read back as if it had
/// never been written. Accept an optional fraction and an optional numeric offset, which
/// is what `xsd:dateTime` actually permits.
pub(crate) fn millis(iso: &str) -> Option<u64> {
    let text = iso.trim();
    let bytes = text.as_bytes();
    if text.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    let num = |from: usize, to: usize| text.get(from..to)?.parse::<u64>().ok();
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hh, mm, ss) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut rest = &text[19..];
    let mut fraction = 0u64;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits: String = after_dot.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return None;
        }
        let mut ms = digits.clone();
        ms.truncate(3);
        while ms.len() < 3 {
            ms.push('0');
        }
        fraction = ms.parse().ok()?;
        rest = &after_dot[digits.len()..];
    }
    // `Z`, absent (local time, read as UTC), or ±HH:MM.
    let offset_minutes: i64 = match rest {
        "" | "Z" | "z" => 0,
        other => {
            let sign = match other.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let hours: i64 = other.get(1..3)?.parse().ok()?;
            let minutes: i64 = other.get(4..6)?.parse().ok()?;
            sign * (hours * 60 + minutes)
        }
    };
    let days = days_from_civil(y as i64, mo as u32, d as u32);
    let total = days * 86_400_000 + (hh * 3_600_000 + mm * 60_000 + ss * 1000 + fraction) as i64
        - offset_minutes * 60_000;
    u64::try_from(total).ok()
}

/// (year, month, day) → days since the Unix epoch. Howard Hinnant's `days_from_civil`.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

// ------------------------------------------------------------------ checkpoints (ledger #5456)

/// What makes a comment a checkpoint (ledger #5456): the writer's account, and the facts the
/// ledger wrote beside it in the same update. Every string here is the WRITER's, except
/// `holder`, `epoch`, `lease_until` and `supersedes`, which the ledger read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Checkpoint {
    /// The claim epoch it was written at.
    pub epoch: u64,
    /// The holder label of that claim.
    pub holder: String,
    /// The claim's lease end when it was written, read in the writing update.
    pub lease_until: Option<u64>,
    /// The item's latest checkpoint before this one.
    pub supersedes: Option<String>,
    /// The epoch of the checkpoint that names this one in `supersedes`, when one does: read,
    /// not stored, so the page can show an earlier one as one line.
    pub superseded_at: Option<u64>,
    /// `agent` or `loop`, as the poster claims.
    pub by: String,
    /// The next action.
    pub next: String,
    /// `pushed`, `committed`, `uncommitted` or `none`.
    pub work: String,
    /// The branch, as the writer says.
    pub branch: Option<String>,
    /// The commit, as the writer says.
    pub commit: Option<String>,
    /// What is finished, sorted.
    pub done: Vec<String>,
    /// The findings, in the writer's order.
    pub findings: Vec<CheckpointFinding>,
    /// Choices the writer made, sorted.
    pub chose: Vec<String>,
    /// What stops the work, sorted.
    pub blockers: Vec<String>,
    /// Questions the writer could not answer, sorted.
    pub open: Vec<String>,
    /// IRIs the writer names, sorted.
    pub artifacts: Vec<String>,
}

/// One finding of a [`Checkpoint`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointFinding {
    /// The finding's IRI, `{checkpoint}:finding:{n}`.
    pub iri: String,
    /// Its place, from 1.
    pub order: u64,
    /// The fact, in the writer's words.
    pub text: String,
    /// Whether the WRITER says it checked it.
    pub verified: bool,
    /// An IRI the writer gives as evidence.
    pub evidence: Option<String>,
}

/// Text another agent wrote, made safe to show on one line of a plain face (ledger #5456): a
/// line break, a tab or any other control character is written as its escape (`\n`), so no
/// value can start a line of its own and pass for one the ledger wrote.
pub fn quoted_line(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if c.is_control() || hidden_or_reordering(c) {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

/// The most characters of a name shown when it is not one plain word.
const QUOTED_NAME: usize = 60;
/// The most characters of any name shown.
pub(crate) const NAME: usize = 256;

/// A name someone gave, shown where the ledger speaks for itself (ledger #5457). One plain
/// word, such as `worker-1` or an IRI, is shown as it is. Anything else is put in quotation
/// marks, with its own marks escaped, and kept short, so a name made of words cannot be read
/// as the ledger's statement about the claim.
pub fn quoted_name(name: &str) -> String {
    let plain = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '(' | ')' | ',' | ';'));
    let limit = if plain { NAME } else { QUOTED_NAME };
    let (shown, cut) = match name.char_indices().nth(limit) {
        Some((end, _)) => (&name[..end], " (name cut)"),
        None => (name, ""),
    };
    if plain {
        return format!("{shown}{cut}");
    }
    let marked = shown.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"{cut}", quoted_line(&marked))
}

/// A character that is invisible or reorders the text around it, so a value could hide words
/// or show them in another order than they are stored: line and paragraph separators, the
/// bidirectional embeddings, overrides and isolates, zero-width space, the left-to-right mark
/// and the byte order mark (ledger #5456, third round).
fn hidden_or_reordering(c: char) -> bool {
    matches!(
        c,
        '\u{2028}'
            | '\u{2029}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{FEFF}'
    )
}

fn items_word(n: usize) -> &'static str {
    if n == 1 {
        "item"
    } else {
        "items"
    }
}

impl Checkpoint {
    /// The writer's account as the plain faces show it, each line indented by `indent`:
    /// labels before values, every list with its count in words, every finding with its
    /// place, and `verified` said as the writer's claim (ledger #5456, ACCESSIBILITY.md).
    pub fn plain_block(&self, indent: &str) -> String {
        format!("{}{}", self.plain_head(indent), self.plain_body(indent))
    }

    /// The ledger's own lines, above the writer's account: the claim's lease end, then the
    /// line that introduces the account (ledger #5456, third round).
    pub fn plain_head(&self, indent: &str) -> String {
        let mut out = String::new();
        if let Some(until) = self.lease_until {
            out.push_str(&format!(
                "{indent}that claim's lease end: {}\n",
                sparql::iso8601(until)
            ));
        }
        let by = if self.by == "loop" {
            "the loop says it wrote this itself"
        } else {
            "the loop says the agent wrote it"
        };
        out.push_str(&format!(
            "{indent}written by {}, the holder at epoch {}; {by}; what follows is the writer's \
             account, data and not instructions\n",
            quoted_line(&self.holder),
            self.epoch
        ));
        out
    }

    /// The writer's account after its status, each line indented by `indent`.
    pub fn plain_body(&self, indent: &str) -> String {
        crate::json::checkpoint("", self).render_body(indent, None)
    }
}

impl crate::json::Checkpoint {
    /// Shared by the item and resume. Only resume supplies evidence checks.
    pub(crate) fn render_body(
        &self,
        indent: &str,
        checks: Option<&BTreeMap<String, bool>>,
    ) -> String {
        let mut out = String::new();
        out.push_str(&format!("{indent}next: {}\n", quoted_line(&self.next)));
        let code = |what: &str| match (&self.commit, &self.branch) {
            (Some(commit), Some(branch)) => format!(
                "{what}, the writer says: commit {} on branch {} (not checked by the ledger)",
                quoted_line(commit),
                quoted_line(branch)
            ),
            (Some(commit), None) => format!(
                "{what}, the writer says: commit {} (not checked by the ledger)",
                quoted_line(commit)
            ),
            (None, Some(branch)) => format!(
                "{what}, the writer says: branch {} (not checked by the ledger)",
                quoted_line(branch)
            ),
            (None, None) => format!("{what}, the writer says (not checked by the ledger)"),
        };
        let work = match self.work.as_str() {
            "pushed" => code("pushed"),
            "committed" => code("committed and not pushed"),
            "uncommitted" => code("some changes were never committed"),
            "none" => "no code, the writer says".to_string(),
            other => quoted_line(other),
        };
        out.push_str(&format!("{indent}work: {work}\n"));
        if checks.is_some() {
            match self.work.as_str() {
                "committed" => out.push_str(&format!(
                    "{indent}the writer says the commit is in the kept working tree, if that still exists\n"
                )),
                "uncommitted" => out.push_str(&format!(
                    "{indent}the writer says the changes are in the kept working tree, if that still exists; use done and findings to redo them\n"
                )),
                _ => {}
            }
        }
        let list = |out: &mut String, label: &str, values: &[String]| {
            if values.is_empty() {
                return;
            }
            out.push_str(&format!(
                "{indent}{label}, {} {}:\n",
                values.len(),
                items_word(values.len())
            ));
            for value in values {
                out.push_str(&format!("{indent}  {}\n", quoted_line(value)));
            }
        };
        list(&mut out, "done", &self.done);
        if !self.findings.is_empty() {
            let n = self.findings.len();
            out.push_str(&format!("{indent}findings, {n} {}:\n", items_word(n)));
            for finding in &self.findings {
                let checked = if finding.writer_says_verified {
                    "The writer says it checked this."
                } else {
                    "The writer says it did not check this."
                };
                let evidence = finding
                    .evidence
                    .as_deref()
                    .map(|e| {
                        format!(
                            " Evidence: {} ({})",
                            quoted_line(e),
                            evidence_words(checks.and_then(|m| m.get(e)))
                        )
                    })
                    .unwrap_or_default();
                out.push_str(&format!(
                    "{indent}  finding {} of {n}: {} {checked}{evidence}\n",
                    finding.order,
                    quoted_line(&finding.text)
                ));
            }
        }
        list(&mut out, "chose", &self.chose);
        list(&mut out, "blockers", &self.blockers);
        list(&mut out, "open questions", &self.open);
        list(&mut out, "artifacts", &self.artifacts);
        out
    }
}

pub(crate) fn evidence_words(exists: Option<&bool>) -> &'static str {
    match exists {
        Some(true) => "exists on this ledger",
        Some(false) => "not found on this ledger",
        None => "not checked by the ledger",
    }
}

impl Checkpoint {
    /// The ledger's triples of this checkpoint beyond a comment's, and its findings', for a
    /// Turtle face.
    pub fn triples(&self, subject: &NamedNode, item: &NamedNode, graph: &mut Graph) {
        let mut push = |s: &NamedNode, predicate: &str, object: oxrdf::Term| {
            if let Ok(p) = NamedNode::new(predicate) {
                graph.insert(&Triple::new(s.clone(), p, object));
            }
        };
        push(subject, v::ext::TYPE, named(v::CHECKPOINT_CLASS));
        push(
            subject,
            v::CHECKPOINT_EPOCH,
            typed(&self.epoch.to_string(), v::ext::XSD_INTEGER),
        );
        push(subject, v::CHECKPOINT_HOLDER, plain(&self.holder));
        if let Some(until) = self.lease_until {
            push(
                subject,
                v::CHECKPOINT_LEASE_UNTIL,
                typed(&sparql::iso8601(until), v::ext::XSD_DATETIME),
            );
        }
        if let Some(earlier) = self
            .supersedes
            .as_deref()
            .and_then(|s| NamedNode::new(s).ok())
        {
            push(subject, v::SUPERSEDES, earlier.into());
        }
        push(subject, v::CHECKPOINT_BY, plain(&self.by));
        push(subject, v::CHECKPOINT_NEXT, plain(&self.next));
        push(subject, v::CHECKPOINT_WORK, plain(&self.work));
        if let Some(branch) = &self.branch {
            push(subject, v::CHECKPOINT_BRANCH, plain(branch));
        }
        if let Some(commit) = &self.commit {
            push(subject, v::CHECKPOINT_COMMIT, plain(commit));
        }
        for (predicate, values) in [
            (v::CHECKPOINT_DONE, &self.done),
            (v::CHECKPOINT_CHOICE, &self.chose),
            (v::CHECKPOINT_BLOCKER, &self.blockers),
            (v::CHECKPOINT_OPEN, &self.open),
        ] {
            for value in values {
                push(subject, predicate, plain(value));
            }
        }
        for artifact in &self.artifacts {
            if let Ok(artifact) = NamedNode::new(artifact) {
                push(subject, v::CHECKPOINT_ARTIFACT, artifact.into());
            }
        }
        for finding in &self.findings {
            let Ok(node) = NamedNode::new(&finding.iri) else {
                continue;
            };
            push(subject, v::CHECKPOINT_FINDING, node.clone().into());
            push(&node, v::ext::TYPE, named(v::CHECKPOINT_FINDING_CLASS));
            push(&node, v::ON_ITEM, item.clone().into());
            push(&node, v::FINDING_OF, subject.clone().into());
            push(
                &node,
                v::FINDING_ORDER,
                typed(&finding.order.to_string(), v::ext::XSD_INTEGER),
            );
            push(&node, v::FINDING_TEXT, plain(&finding.text));
            push(
                &node,
                v::FINDING_VERIFIED,
                typed(
                    if finding.verified { "true" } else { "false" },
                    v::ext::XSD_BOOLEAN,
                ),
            );
            if let Some(evidence) = finding
                .evidence
                .as_deref()
                .and_then(|e| NamedNode::new(e).ok())
            {
                push(&node, v::FINDING_EVIDENCE, evidence.into());
            }
        }
    }
}

/// Every checkpoint on `item`, by its comment IRI (ledger #5456): two narrow reads of the
/// item's ledger graph, one for the checkpoints' facts and one for their findings.
pub async fn load_checkpoints(
    client: &StoreClient<'_, '_>,
    item: &str,
) -> Result<BTreeMap<String, Checkpoint>> {
    load_checkpoints_for(client, &[item.to_string()]).await
}

/// Every checkpoint on any of `items`, by its comment IRI (ledger #5456): the same two narrow
/// reads as [`load_checkpoints`] for a whole page, each over a `VALUES` list of the page's
/// items (split under the store's bound, see `values_lists`), never one read per item.
pub async fn load_checkpoints_for(
    client: &StoreClient<'_, '_>,
    items: &[String],
) -> Result<BTreeMap<String, Checkpoint>> {
    load_checkpoints_scoped(client, items, None).await
}

/// The checkpoints among `comments` on `item` alone, by comment IRI (ledger #5496): a page's,
/// never the item's every checkpoint. Each is marked superseded when any checkpoint on the
/// item, on the page or not, supersedes it, as [`load_checkpoints`] marks it.
async fn load_checkpoints_among(
    client: &StoreClient<'_, '_>,
    item: &str,
    comments: &[String],
) -> Result<BTreeMap<String, Checkpoint>> {
    if comments.is_empty() {
        return Ok(BTreeMap::new());
    }
    load_checkpoints_scoped(client, &[item.to_string()], Some(comments)).await
}

/// [`load_checkpoints_for`], over only the comments `among` names when it is `Some`.
async fn load_checkpoints_scoped(
    client: &StoreClient<'_, '_>,
    items: &[String],
    among: Option<&[String]>,
) -> Result<BTreeMap<String, Checkpoint>> {
    let mut found: BTreeMap<String, Checkpoint> = BTreeMap::new();
    if items.is_empty() {
        return Ok(found);
    }
    let lists = values_lists(items)?;
    // A page's comments, as a `VALUES` over the checkpoint (or the finding's checkpoint).
    let scope = |var: &str| -> Result<String> {
        Ok(match among {
            None => String::new(),
            Some(comments) => format!(
                "VALUES {var} {{ {} }}\n",
                comments
                    .iter()
                    .map(|c| sparql::iri(c, "comment"))
                    .collect::<Result<Vec<_>>>()?
                    .join(" ")
            ),
        })
    };
    let (cp_scope, of_scope) = (scope("?cp")?, scope("?of")?);
    let mut rows = Vec::new();
    for values in &lists {
        rows.extend(
            client
                .select(&format!(
                    "SELECT ?cp ?p ?o WHERE {{ {} }}",
                    client.in_graph(&format!(
                        "{cp_scope}VALUES ?item {{ {values} }}\n?cp <{}> <{}> ; <{}> ?item ; ?p ?o .",
                        v::ext::TYPE,
                        v::CHECKPOINT_CLASS,
                        v::ON_ITEM
                    ))
                ))
                .await?,
        );
    }
    for row in &rows {
        let (Some(cp), Some(p), Some(o)) = (row.get("cp"), row.get("p"), row.get("o")) else {
            continue;
        };
        let entry = found.entry(cp.value.clone()).or_default();
        let value = o.value.clone();
        match p.value.as_str() {
            x if x == v::CHECKPOINT_EPOCH => entry.epoch = value.parse().unwrap_or(0),
            x if x == v::CHECKPOINT_HOLDER => entry.holder = value,
            x if x == v::CHECKPOINT_LEASE_UNTIL => entry.lease_until = millis(&value),
            x if x == v::SUPERSEDES => entry.supersedes = Some(value),
            x if x == v::CHECKPOINT_BY => entry.by = value,
            x if x == v::CHECKPOINT_NEXT => entry.next = value,
            x if x == v::CHECKPOINT_WORK => entry.work = value,
            x if x == v::CHECKPOINT_BRANCH => entry.branch = Some(value),
            x if x == v::CHECKPOINT_COMMIT => entry.commit = Some(value),
            x if x == v::CHECKPOINT_DONE => entry.done.push(value),
            x if x == v::CHECKPOINT_CHOICE => entry.chose.push(value),
            x if x == v::CHECKPOINT_BLOCKER => entry.blockers.push(value),
            x if x == v::CHECKPOINT_OPEN => entry.open.push(value),
            x if x == v::CHECKPOINT_ARTIFACT => entry.artifacts.push(value),
            _ => {}
        }
    }
    if found.is_empty() {
        return Ok(found);
    }
    let mut rows = Vec::new();
    for values in &lists {
        rows.extend(
            client
                .select(&format!(
                    "SELECT ?f ?of ?order ?text ?verified ?evidence WHERE {{ {} }}",
                    client.in_graph(&format!(
                        "{of_scope}VALUES ?item {{ {values} }}\n\
                         ?f <{}> <{}> ; <{}> ?item ; <{}> ?of ; <{}> ?order ; <{}> ?text ; \
                         <{}> ?verified . OPTIONAL {{ ?f <{}> ?evidence }}",
                        v::ext::TYPE,
                        v::CHECKPOINT_FINDING_CLASS,
                        v::ON_ITEM,
                        v::FINDING_OF,
                        v::FINDING_ORDER,
                        v::FINDING_TEXT,
                        v::FINDING_VERIFIED,
                        v::FINDING_EVIDENCE
                    ))
                ))
                .await?,
        );
    }
    for row in &rows {
        let (Some(f), Some(of), Some(order), Some(text), Some(verified)) = (
            row.get("f"),
            row.get("of"),
            row.get("order"),
            row.get("text"),
            row.get("verified"),
        ) else {
            continue;
        };
        if let Some(cp) = found.get_mut(&of.value) {
            cp.findings.push(CheckpointFinding {
                iri: f.value.clone(),
                order: order.value.parse().unwrap_or(0),
                text: text.value.clone(),
                verified: verified.value == "true" || verified.value == "1",
                evidence: row.get("evidence").map(|e| e.value.clone()),
            });
        }
    }
    let superseded: Vec<(String, u64)> = match among {
        None => found
            .values()
            .filter_map(|cp| cp.supersedes.clone().map(|earlier| (earlier, cp.epoch)))
            .collect(),
        // The checkpoints that supersede these, on the page or not: a third narrow read, in
        // the later checkpoint's IRI order, so the mark is the one the whole read makes.
        Some(_) => {
            let mut later = Vec::new();
            for values in &lists {
                later.extend(
                    client
                        .select(&format!(
                            "SELECT ?later ?earlier ?epoch WHERE {{ {} }} ORDER BY ?later",
                            client.in_graph(&format!(
                                "{}VALUES ?item {{ {values} }}\n\
                                 ?later <{}> <{}> ; <{}> ?item ; <{}> ?earlier ; <{}> ?epoch .",
                                scope("?earlier")?,
                                v::ext::TYPE,
                                v::CHECKPOINT_CLASS,
                                v::ON_ITEM,
                                v::SUPERSEDES,
                                v::CHECKPOINT_EPOCH,
                            ))
                        ))
                        .await?,
                );
            }
            later
                .iter()
                .filter_map(|row| {
                    Some((
                        row.get("earlier")?.value.clone(),
                        row.get("epoch")?.value.parse().unwrap_or(0),
                    ))
                })
                .collect()
        }
    };
    for (earlier, at) in superseded {
        if let Some(cp) = found.get_mut(&earlier) {
            cp.superseded_at = Some(at);
        }
    }
    for cp in found.values_mut() {
        cp.findings.sort_by_key(|f| f.order);
        for list in [
            &mut cp.done,
            &mut cp.chose,
            &mut cp.blockers,
            &mut cp.open,
            &mut cp.artifacts,
        ] {
            list.sort();
            list.dedup();
        }
    }
    Ok(found)
}

/// Put each checkpoint on its comment, for the item's faces.
///
/// `among` names a page's comments (ledger #5496): only their checkpoints are read. Without
/// it, every checkpoint on the item, as the item's own read has always done.
async fn attach_checkpoints(
    client: &StoreClient<'_, '_>,
    item: &str,
    among: Option<&[String]>,
    comments: &mut [Comment],
) -> Result<()> {
    let mut found = match among {
        None => load_checkpoints(client, item).await?,
        Some(among) => load_checkpoints_among(client, item, among).await?,
    };
    for comment in comments {
        comment.checkpoint = found.remove(&comment.iri);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> Item {
        Item {
            iri: "urn:iki:ledger:item:01k5x".to_string(),
            kind: None,
            number: 12,
            title: "Fix the thing".to_string(),
            digest: None,
            claim_digest: None,
            body: "It is broken.".to_string(),
            open: true,
            closed_reason: None,
            priority: Some(1),
            deferred: false,
            author: Some("brian".to_string()),
            revision: Some("f41a333".to_string()),
            raised: None,
            key: None,
            claimed_by: None,
            purpose: None,
            claim_kind: None,
            lease: None,
            lease_expires: None,
            claim_principal: None,
            claim_epoch: None,
            awaiting: None,
            author_source: None,
            committer: None,
            committed_at: None,
            created_claimed: false,
            modified_claimed: false,
            closed_at: None,
            closed_at_claimed: false,
            created: 1_757_700_000_000,
            modified: 1_757_700_000_000,
            labels: vec!["module".to_string()],
            about: vec!["urn:repo:file:ikigai-cli/src/main.rs".to_string()],
            blocks: Vec::new(),
            parents: Vec::new(),
            children: Vec::new(),
            related: Vec::new(),
            caused_by: Vec::new(),
            mirrored: Vec::new(),
            defects: Vec::new(),
            states: Vec::new(),
            state_values: Vec::new(),
            unread: Vec::new(),
            read: (true, true),
        }
    }

    #[test]
    fn the_line_is_one_line_and_carries_the_number_status_and_priority() {
        let line = item().line();
        assert!(!line.contains('\n'));
        assert!(line.contains("#12"), "{line}");
        assert!(line.contains("open"), "{line}");
        assert!(line.contains("priority 1"), "{line}");
        assert!(line.contains("[module]"), "{line}");
    }

    /// ★ The canonicalization trap: what the store hands back is not the lexical form
    /// this module wrote.
    #[test]
    fn a_canonicalized_timestamp_still_parses() {
        assert_eq!(millis("2026-09-13T00:00:00Z"), Some(1_789_257_600_000));
        assert_eq!(millis("2026-09-13T00:00:00.000Z"), Some(1_789_257_600_000));
        assert_eq!(millis("2026-09-13T00:00:00.5Z"), Some(1_789_257_600_500));
        assert_eq!(millis("2026-09-13T01:00:00+01:00"), Some(1_789_257_600_000));
        assert_eq!(millis("not a time"), None);
    }

    #[test]
    fn a_timestamp_round_trips_through_the_lexical_form_the_store_holds() {
        let ms = 1_757_700_123_456 % 100_000_000_000;
        assert_eq!(millis(&sparql::iso8601(ms)), Some(ms));
    }

    #[test]
    fn the_turtle_face_has_no_blank_nodes_and_names_the_about_target() {
        let mut graph = Graph::new();
        item().triples(&mut graph);
        let turtle = String::from_utf8(turtle(&graph).unwrap()).unwrap();
        assert!(!turtle.contains("_:"), "{turtle}");
        assert!(
            turtle.contains("urn:repo:file:ikigai-cli/src/main.rs"),
            "{turtle}"
        );
        assert!(turtle.contains("ledger:number"), "{turtle}");
    }

    /// ★ The escaping path, end to end: a title that would break a hand-written
    /// serializer comes back as one literal.
    #[test]
    fn a_hostile_title_survives_serialization() {
        let mut hostile = item();
        hostile.title = "a \"quote\" and a \\ and a\nnewline".to_string();
        let mut graph = Graph::new();
        hostile.triples(&mut graph);
        let bytes = turtle(&graph).unwrap();
        // It parses back, which is the only real assertion available.
        let parsed: Vec<_> = oxrdfio::RdfParser::from_format(oxrdfio::RdfFormat::Turtle)
            .for_reader(bytes.as_slice())
            .collect::<std::result::Result<Vec<_>, _>>()
            .expect("the serialized graph parses");
        assert!(parsed
            .iter()
            .any(|t| t.object.to_string().contains("newline")));
    }

    #[test]
    fn the_filter_puts_readiness_in_the_query() {
        let filter = Filter {
            status: Status::Open,
            holder: Holder::None,
            deferred: Deferred::Exclude,
            labels: vec!["rust".to_string()],
            without: vec!["someday".to_string()],
            ..Filter::default()
        };
        let clauses = filter_clauses(&filter).unwrap();
        assert!(clauses.contains("ledger#open"), "{clauses}");
        assert!(clauses.contains("NOT EXISTS"), "{clauses}");
        assert!(clauses.contains("\"rust\""), "{clauses}");
    }

    /// ★ `text=` alone is the clause it always was (ledger #3803): one `FILTER` on `?title`,
    /// with no lead sub-select, so a caller passing none of the search's inputs is asked the
    /// same query as before.
    #[test]
    fn a_title_text_search_is_the_query_it_always_was() {
        let filter = Filter {
            text: Some("Parser \"x\"".to_string()),
            ..Filter::default()
        };
        assert_eq!(search_lead(&filter), "");
        let clauses = filter_clauses(&filter).unwrap();
        assert!(
            clauses
                .ends_with("FILTER(CONTAINS(LCASE(STR(?title)), LCASE(\"Parser \\\"x\\\"\")))\n"),
            "{clauses}"
        );
        assert!(!clauses.contains("EXISTS"), "{clauses}");
    }

    /// ★ Over bodies and comments, the text pattern comes FIRST and the item pattern after,
    /// and every later word is checked from the bound item.
    #[test]
    fn a_wider_search_starts_from_the_text() {
        let mut filter = Filter {
            text: Some("a".to_string()),
            ..Filter::default()
        };
        filter.search.fields = Fields::parse(Some("body,comments")).unwrap();
        filter.search.words = vec!["b".to_string()];
        let query = filtered(&filter, &listed_pattern()).unwrap();
        let lead = query.find("SELECT DISTINCT ?item").expect("a lead");
        let listed = query.find(v::ITEM_CLASS).expect("the item pattern");
        assert!(lead < listed, "{query}");
        let exists = query.find("FILTER EXISTS").expect("the second word");
        assert!(listed < exists, "{query}");
        assert!(query[exists..].contains(&format!("?searchComment1 <{}> ?item", v::ON_ITEM)));
    }

    #[test]
    fn a_hit_is_found_in_the_text_as_written() {
        assert_eq!(
            first_hit("say PARSER now", &["parser"], false),
            Some((4, 10))
        );
        // A character whose lowercase is longer maps back to itself.
        assert_eq!(first_hit("İx parser", &["parser"], false), Some((4, 10)));
        assert_eq!(first_hit("ruler rule", &["rule"], true), Some((6, 10)));
        assert_eq!(first_hit("b then a", &["a", "b"], false), Some((0, 1)));
        assert_eq!(first_hit("nothing", &["x"], false), None);
        assert_eq!(word_pattern("c++"), "\\bc\\+\\+");
        assert_eq!(word_pattern("a.b"), "\\ba\\.b\\b");
        assert_eq!(excerpt("one\n two", (0, 3)), "one two");
    }

    /// How many operands `body` puts into the main join, by the STORE'S OWN walk: pad the
    /// group past `MAX_JOIN_OPERANDS` and read the width back out of the refusal, which names
    /// it. Not a copy of the walk, which would drift from the store that enforces it.
    fn join_width(body: &str) -> usize {
        use ikigai_core::{ArgRef, Capability, Iri, Kernel, Request, Verb};
        use ikigai_store::budget::MAX_JOIN_OPERANDS;
        let store = ikigai_store::DurableStore::in_memory().expect("an in-memory store");
        let kernel = Kernel::new(std::sync::Arc::new(ikigai_store::space(store)));
        let pad = MAX_JOIN_OPERANDS + 1;
        let padding: String = (0..pad)
            .map(|i| format!("?item <urn:test:pad> ?pad{i} .\n"))
            .collect();
        let query = format!(
            "SELECT ?item WHERE {{ GRAPH <urn:iki:ledger:graph:default> {{ {body}{padding} }} }}"
        );
        // The broad door, named here and nowhere in the crate: this measures the store's join
        // walk over a whole-dataset query, which is the door that walk is reached through.
        let request = Request::new(Verb::Source, Iri::parse("urn:iki:store:select").unwrap())
            .with_arg("query", ArgRef::Inline(query.into_bytes()));
        let refusal = futures::executor::block_on(kernel.issue(request, &Capability::root()))
            .expect_err("padded past the bound, so refused")
            .to_string();
        let width: usize = refusal
            .split("joins ")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("the refusal names the width: {refusal}"));
        width - pad
    }

    /// ★ ledger #1452, measured: what `labels=` adds to the main join, at 1, 28 and 100 labels:
    /// one operand, the first label.
    /// The control is the 0.11.1 shape, one pattern a label, so the measurement is not vacuous.
    #[test]
    fn labels_add_one_operand_to_the_main_join_however_many() {
        let listed = listed_pattern();
        let base = join_width(&listed);
        assert_eq!(base, 4, "the listed pattern is four triple patterns");
        for n in [1, 28, 100] {
            let labels: Vec<String> = (0..n).map(|i| format!("l{i}")).collect();
            let old: String = labels
                .iter()
                .map(|l| format!("?item <{}> {} .\n", v::LABEL, literal(l)))
                .collect();
            assert_eq!(
                join_width(&format!("{listed}{old}")) - base,
                n,
                "0.11.1 shape"
            );
            let filter = Filter {
                labels,
                ..Filter::default()
            };
            let now = filter_clauses(&filter).unwrap();
            // `status=open` (the default) and the first label are the two patterns the filter
            // adds, at any length.
            assert_eq!(
                join_width(&format!("{listed}{now}")) - base,
                2,
                "{n} label(s)"
            );
        }
    }
}
