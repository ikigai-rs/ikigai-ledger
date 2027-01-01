//! **A declared close condition** (ledger #4825, step 1 of `docs/design/close-condition.md`).
//!
//! Some work is done only once several parties have each done their part. An item may carry a
//! **close condition**: a conjunction of **requirements**, each naming a party set (the items
//! linked to this one by one link type, optionally only those with one label, or a list of
//! principals) and the evidence kinds each party's part must carry. `close reason=done` checks
//! it inside the close's own update and fails closed.
//!
//! This module is the part with no store: the evidence kinds a host registers, the
//! declaration's rules (the same rules `ledger:ConditionShape` publishes, held together by the
//! agreement test in `tests/close_condition.rs`), the missing query's template and the
//! documented rename for a ledger named `acknowledgment`. The resources are in
//! `endpoints/condition.rs`.
//!
//! ⚠ **The ledger checks who acknowledged and the FORM of the evidence, never what the evidence
//! says.** A kind is an IRI pattern: a CI run's IRI does not say the run was green.

use std::collections::BTreeSet;

use ikigai_core::{Error, Result};
use oxrdf::{NamedOrBlankNode, Term, Triple};

use crate::vocabulary as v;

/// The IRI prefix of an evidence kind: `urn:iki:ledger:evidence-kind:name:{name}`.
pub const KIND_PREFIX: &str = "urn:iki:ledger:evidence-kind:name:";

/// The name of the acknowledgment resource, `urn:iki:ledger:{ledger}:acknowledgment`, and so a
/// reserved ledger name.
pub const ACKNOWLEDGMENT: &str = "acknowledgment";

/// The missing query, as published: `$GRAPH`, `$ITEM` and `$KINDS` are filled by
/// [`missing_query`].
pub const MISSING_QUERY: &str = include_str!("condition/missing.rq");

/// The documented rename of a ledger, run on the OLD release against a backup before
/// upgrading, for a store that holds a ledger named `acknowledgment`: `$FROM` and `$TO` are the
/// old and new names. It moves the ledger's three graphs and rewrites every IRI that embeds the
/// name, in every graph (a mirror in another ledger names it too).
pub const RENAME_LEDGER_UPDATE: &str = include_str!("condition/rename_ledger.ru");

/// The `editKind` of a declaration and of a removal.
pub const EDIT_CONDITION: &str = "condition";
/// The `editKind` of a removal.
pub const EDIT_UNCONDITION: &str = "uncondition";

/// The name of the checkpoint Sink, `urn:iki:ledger:{ledger}:checkpoint` (ledger #5456), and so
/// a reserved ledger name.
pub const CHECKPOINT: &str = "checkpoint";

/// The sentence a host refuses to start with when its store holds a ledger named
/// [`CHECKPOINT`] (see [`preflight`]).
pub fn checkpoint_name_refusal() -> String {
    format!(
        "the ledger \"{CHECKPOINT}\" has the name of the new checkpoint resource \
         urn:iki:ledger:{CHECKPOINT}, so it cannot be served under that name. Rename it before \
         upgrading: see the release notes. Nothing was changed."
    )
}

/// The sentence a host refuses to start with when its store holds a ledger named
/// [`ACKNOWLEDGMENT`] (see [`preflight`]).
pub fn reserved_name_refusal() -> String {
    format!(
        "the ledger \"{ACKNOWLEDGMENT}\" has the name of the new acknowledgment resource \
         urn:iki:ledger:{ACKNOWLEDGMENT}, so it cannot be served under that name. Rename it \
         before upgrading: see the release notes. Nothing was changed."
    )
}

/// **Run at boot, before serving** (ledger #4825): refuse to start over a store that holds a
/// ledger named [`ACKNOWLEDGMENT`], which this release reserves for the acknowledgment
/// resource. Reads the store's graph list under root and changes nothing. A host that skips it
/// still never serves that ledger under the Sink's name, since the Sink is bound first; it just
/// does not learn why the ledger went quiet.
pub async fn preflight(kernel: &ikigai_core::Kernel) -> Result<()> {
    let request = ikigai_core::Request::new(
        ikigai_core::Verb::Source,
        ikigai_core::Iri::parse(crate::sparql::STORE_GRAPHS).expect("a constant IRI"),
    );
    let listed = kernel
        .issue(request, &ikigai_core::Capability::root())
        .await?;
    let text = String::from_utf8_lossy(&listed.bytes);
    // ★ `checkpoint` is reserved since ledger #5456, for the checkpoint Sink, the same way.
    for (name, refusal) in [
        (ACKNOWLEDGMENT, reserved_name_refusal()),
        (CHECKPOINT, checkpoint_name_refusal()),
    ] {
        let reserved = crate::Ledger::default_with_name_unchecked(name).graph();
        if text
            .lines()
            .map(str::trim)
            .any(|graph| graph == reserved || graph.starts_with(&format!("{reserved}:")))
        {
            return Err(Error::Conflict(refusal));
        }
    }
    Ok(())
}

/// A kind of evidence a host registers: a name, a label in words, and the XPath regular
/// expression (SPARQL `REGEX`) an evidence IRI of this kind matches.
///
/// Host configuration, like policies and lifecycles: a ledger cannot redefine what "a CI run"
/// means by writing a triple.
#[derive(Clone, Debug)]
pub struct EvidenceKind {
    name: String,
    label: String,
    pattern: String,
    regex: regex::Regex,
}

impl EvidenceKind {
    /// A kind, checked: the name in the ledger-name grammar (lowercase letters, digits, `-`),
    /// a label in words, and a pattern that compiles.
    pub fn new(name: &str, label: &str, pattern: &str) -> Result<Self> {
        let bad = |detail: String| Error::InvalidArgument {
            name: "evidence-kind".to_string(),
            detail,
        };
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(bad(format!(
                "the evidence kind name `{name}` may hold only lowercase letters, digits and `-`"
            )));
        }
        if label.trim().is_empty() {
            return Err(bad(format!(
                "the evidence kind `{name}` needs a label in words, such as `a CI run`"
            )));
        }
        let regex = regex::Regex::new(pattern).map_err(|error| {
            bad(format!(
                "the evidence kind `{name}`'s pattern does not compile: {error}"
            ))
        })?;
        Ok(EvidenceKind {
            name: name.to_string(),
            label: label.to_string(),
            pattern: pattern.to_string(),
            regex,
        })
    }

    /// Its name, the last segment of its IRI.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its label in words (`a CI run`).
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Its pattern.
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// `urn:iki:ledger:evidence-kind:name:{name}`.
    pub fn iri(&self) -> String {
        format!("{KIND_PREFIX}{}", self.name)
    }

    /// Whether an evidence IRI is of this kind.
    pub fn matches(&self, evidence: &str) -> bool {
        self.regex.is_match(evidence)
    }
}

/// The three kinds the crate ships for the release cascade, OFFERED and not registered: a host
/// registers them with [`crate::SpaceConfig::evidence_kinds`], as it registers policies.
pub fn shipped_evidence_kinds() -> Vec<EvidenceKind> {
    [
        (
            "github-pull",
            "a pull request",
            r"^https://github\.com/[^/]+/[^/]+/pull/[0-9]+$",
        ),
        (
            "github-commit",
            "a commit",
            r"^https://github\.com/[^/]+/[^/]+/commit/[0-9a-f]{7,40}$",
        ),
        (
            "github-actions-run",
            "a CI run",
            r"^https://github\.com/[^/]+/[^/]+/actions/runs/[0-9]+(/job/[0-9]+)?$",
        ),
    ]
    .iter()
    .map(|(name, label, pattern)| {
        EvidenceKind::new(name, label, pattern).expect("a shipped kind is well formed")
    })
    .collect()
}

/// The most SPARQL text one check of a close condition sends by default, 128 KiB (ledger #4825,
/// the second review of PR 175). The check lists an item's parties and their records, about
/// 934 bytes a party, so this is what bounds how many parties a condition can check: about
/// 120. Chosen on the time a checked close holds the store's write, which grows faster than its
/// parties (in a release build, 0.1 s to 0.4 s at 100 parties, 0.6 s to 1.6 s at 200, 4 s to 6 s at 600, and 7 s to 19 s
/// from 1,000 on): `tests/close_condition_query_bound.rs`. A host sets another with
/// [`crate::SpaceConfig::condition_query_bytes`], up to [`MOST_QUERY_BYTES`].
pub const DEFAULT_QUERY_BYTES: usize = 128 * 1024;

/// The most a host may set: the store's own limit, past which it refuses any query or update
/// before parsing it. About 1,100 parties. ⚠ Past about 1,000 parties a check also meets the
/// store's own query time budget (5 s by default): see [`crate::SpaceConfig::condition_query_bytes`].
pub const MOST_QUERY_BYTES: usize = ikigai_store::limits::MAX_SPARQL_BYTES;

/// The read that finds the lists the missing query names, as published: `$GRAPH` and `$ITEM`
/// are filled by [`lists_query`]. One row per IRI, `?list` naming its list.
pub const LISTS_QUERY: &str = include_str!("condition/lists.rq");

/// The IRIs the missing query may read, by list, as [`LISTS_QUERY`] answers them: what keeps a
/// close's check in proportion to its item and its parties (ledger #4825).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lists {
    lists: std::collections::BTreeMap<String, BTreeSet<String>>,
}

impl Lists {
    /// The list names, each the placeholder `$` and its name in capitals.
    pub const NAMES: [&'static str; 7] = [
        "conditions",
        "requirements",
        "parties",
        "events",
        "away",
        "acknowledgments",
        "withdrawals",
    ];

    /// Put `iri` in the list `list` (one of [`Lists::NAMES`]); any other name is refused.
    pub fn push(&mut self, list: &str, iri: &str) -> Result<()> {
        if !Self::NAMES.contains(&list) {
            return Err(Error::Endpoint(format!(
                "`{list}` is not one of the missing query's lists"
            )));
        }
        crate::sparql::iri(iri, list)?;
        self.lists
            .entry(list.to_string())
            .or_default()
            .insert(iri.to_string());
        Ok(())
    }

    /// The IRIs of one list.
    pub fn get(&self, list: &str) -> impl Iterator<Item = &str> {
        self.lists
            .get(list)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }

    /// How many IRIs all the lists hold together.
    pub fn len(&self) -> usize {
        self.lists.values().map(BTreeSet::len).sum()
    }

    /// How many items are linked to the item, here or in another ledger: the lists that grow
    /// with its parties.
    pub fn linked(&self) -> usize {
        self.get("parties").count() + self.get("away").count()
    }

    /// Whether every list is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn filled(&self, template: &str) -> Result<String> {
        let mut out = template.to_string();
        for name in Self::NAMES {
            let listed: Vec<String> = self
                .get(name)
                .map(|iri| crate::sparql::iri(iri, name))
                .collect::<Result<_>>()?;
            out = out.replace(&format!("${}", name.to_uppercase()), &listed.join(" "));
        }
        Ok(out)
    }
}

/// [`LISTS_QUERY`] for `item` in `graph`.
pub fn lists_query(graph: &str, item: &str) -> Result<String> {
    Ok(LISTS_QUERY
        .replace("$GRAPH", &crate::sparql::iri(graph, "graph")?)
        .replace("$ITEM", &crate::sparql::iri(item, "item")?))
}

/// The missing query for `item` in `graph`, with the host's `kinds` and the item's `lists`
/// bound.
pub fn missing_query(
    graph: &str,
    item: &str,
    kinds: &[EvidenceKind],
    lists: &Lists,
) -> Result<String> {
    fill(MISSING_QUERY, graph, item, kinds, lists)
}

/// The template's body, between `#BEGIN` and `#END`, filled, with every variable renamed so
/// that it can sit inside another update's `WHERE` as a `FILTER NOT EXISTS` without meeting
/// that update's own variables. Its prefixed names need [`PREFIXES`] ahead of the update.
pub fn missing_pattern(item: &str, kinds: &[EvidenceKind], lists: &Lists) -> Result<String> {
    let query = missing_body()?;
    let body: String = query
        .lines()
        .filter(|line| !line.ends_with("# READ_ONLY"))
        .map(|line| match line.find('#') {
            Some(at) => &line[..at],
            None => line,
        })
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let renamed = regex::Regex::new(r"\?([A-Za-z_][A-Za-z0-9_]*)")
        .expect("a constant pattern")
        .replace_all(&body, "?condition_$1")
        .into_owned();
    // The graph is the update's own: the body sits inside its GRAPH block.
    fill(&renamed, "", item, kinds, lists)
}

fn missing_body() -> Result<&'static str> {
    let start = MISSING_QUERY
        .find("#BEGIN\n")
        .ok_or_else(|| Error::Endpoint("the missing query has no #BEGIN".to_string()))?
        + "#BEGIN\n".len();
    let end = MISSING_QUERY
        .find("#END")
        .ok_or_else(|| Error::Endpoint("the missing query has no #END".to_string()))?;
    Ok(&MISSING_QUERY[start..end])
}

/// The same gaps for all open items with a close condition, evaluated in one snapshot.
/// No VALUES lists are needed by this read: they scope the copy for a close's write, not
/// the graph-select's snapshot. Without a prior list read there is no stale-list branch.
pub(crate) fn open_missing_pattern(
    graph: &str,
    kinds: &[EvidenceKind],
    diagnostics: bool,
) -> Result<String> {
    bulk_missing_pattern(
        graph,
        kinds,
        diagnostics,
        "ledger:closeWhen",
        "?item a ledger:Item ; ledger:status ledger:open ; ledger:number ?number .",
    )
}

/// One row per item with a gap. The listing applies its own status constraint,
/// including closed items when requested. Keep gap variables local to this subquery.
pub(crate) fn unmet_items(graph: &str, kinds: &[EvidenceKind]) -> Result<String> {
    let missing = bulk_missing_pattern(graph, kinds, false, "ledger:closeWhen", "")?;
    Ok(format!("{{ SELECT DISTINCT ?item WHERE {{ {missing} }} }}"))
}

/// Use the same read snapshot and minimum-count subquery for ready and close conditions.
/// A claim scopes both to its one item, while next checks all open items together.
pub fn ready_missing_query(
    graph: &str,
    item: Option<&str>,
    kinds: &[EvidenceKind],
) -> Result<String> {
    let scope = match item {
        Some(item) => format!("VALUES ?item {{ {} }}", crate::sparql::iri(item, "item")?),
        None => "?item ledger:status ledger:open .".to_string(),
    };
    let pattern = bulk_missing_pattern(graph, kinds, true, "ledger:readyWhen", &scope)?;
    Ok(format!("{PREFIXES}SELECT DISTINCT ?item ?req ?party ?why ?kind ?principal ?withdrawn \
        ?requirementLabel ?partyNumber ?minimum WHERE {{ {pattern} }} ORDER BY ?item ?req ?party ?kind ?why"))
}

fn bulk_missing_pattern(
    graph: &str,
    kinds: &[EvidenceKind],
    diagnostics: bool,
    edge: &str,
    scope: &str,
) -> Result<String> {
    static LIST_VALUES: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let lists = LIST_VALUES.get_or_init(|| {
        regex::Regex::new(r"VALUES \?\w+ \{ \$[A-Z]+ \}").expect("constant pattern")
    });
    let (body, _) = missing_body()?
        .split_once("} UNION { # STALE")
        .ok_or_else(|| Error::Endpoint("the missing query has no stale-list branch".into()))?;
    let body = lists
        .replace_all(body, "")
        .replace("# BULK_PROJECT_ITEM", "?item")
        .replace("# BULK_GROUP_ITEM", "?item")
        .replace(
            "# BULK_PARTY_NUMBER",
            if diagnostics {
                "OPTIONAL { ?party ledger:number ?partyNumber }"
            } else {
                ""
            },
        )
        .replace("ledger:closeWhen", edge)
        .replace("# BULK_OPEN", scope)
        .replace("# BULK_MINIMUM", "BIND(COALESCE(?declared, 1) AS ?minimum)")
        .replace(
            "# BULK_ITEMS",
            &format!(
                "{scope} ?item {edge} ?countCondition . ?countCondition ledger:requires ?req ."
            ),
        )
        .replace("$ITEM", "?item")
        .replace("$KINDS", &kind_rows(kinds));
    let graph = crate::sparql::iri(graph, "graph")?;
    let label = if diagnostics {
        "OPTIONAL { ?req <http://www.w3.org/2000/01/rdf-schema#label> ?requirementLabel }"
    } else {
        ""
    };
    Ok(format!("GRAPH {graph} {{ {body} }} {label} }}"))
}

pub(crate) const OPEN_MISSING_COLUMNS: &str =
    "?item ?number ?req ?party ?why ?kind ?principal ?withdrawn";

/// The prefixes the template's names use, for an update that carries [`missing_pattern`].
pub const PREFIXES: &str = "PREFIX ledger: <https://ikigai-rs.dev/ns/ledger#>\n\
                            PREFIX kind: <urn:iki:ledger:evidence-kind:name:>\n";

fn kind_rows(kinds: &[EvidenceKind]) -> String {
    let rows: Vec<String> = kinds
        .iter()
        .map(|kind| {
            format!(
                "(<{}> {})",
                kind.iri(),
                crate::sparql::literal(kind.pattern())
            )
        })
        .collect();
    rows.join(" ")
}

fn fill(
    template: &str,
    graph: &str,
    item: &str,
    kinds: &[EvidenceKind],
    lists: &Lists,
) -> Result<String> {
    let item = crate::sparql::iri(item, "item")?;
    let mut filled = lists
        .filled(template)?
        .replace("$ITEM", &item)
        .replace("$KINDS", &kind_rows(kinds));
    if !graph.is_empty() {
        filled = filled.replace("$GRAPH", &crate::sparql::iri(graph, "graph")?);
    }
    let mut placeholders = vec![
        "$GRAPH".to_string(),
        "$ITEM".to_string(),
        "$KINDS".to_string(),
    ];
    placeholders.extend(
        Lists::NAMES
            .iter()
            .map(|name| format!("${}", name.to_uppercase())),
    );
    for placeholder in placeholders {
        if filled.contains(&placeholder) && !(placeholder == "$GRAPH" && graph.is_empty()) {
            return Err(Error::Endpoint(format!(
                "the missing query still carries `{placeholder}` after filling"
            )));
        }
    }
    Ok(filled)
}

/// A declaration, as checked: what is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// `ledger:overridable`, when the declaration says.
    pub overridable: Option<bool>,
    /// The requirements, in the order the content lists them: requirement 1 first.
    pub requirements: Vec<Requirement>,
}

/// One requirement of a [`Declaration`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requirement {
    /// Its name in words (`rdfs:label`).
    pub label: String,
    /// Who must do their part.
    pub parties: Parties,
    /// The evidence kinds each party's part must carry, as IRIs.
    pub kinds: Vec<String>,
    /// `ledger:minParties`, for item parties.
    pub min_parties: Option<u64>,
}

/// A requirement's party set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parties {
    /// The items linked to the condition's item by this link (`ledger:parent`,
    /// `ledger:related` or `ledger:blocks`), only those holding the label when one is given.
    Items {
        /// The link predicate's IRI.
        link: String,
        /// `ledger:partyLabel`.
        label: Option<String>,
    },
    /// These principals, each of which must acknowledge.
    Principals(Vec<String>),
}

const PARTY_LINKS: [&str; 3] = [v::PARENT, v::RELATED, v::BLOCKS];
const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";

fn nothing_written(sentence: String) -> String {
    format!("{sentence} Nothing was written.")
}

/// Read a declaration out of Turtle and check it against the rules `ledger:ConditionShape`
/// publishes. The refusal is one sentence that names the requirement, the term and what it
/// accepts, and says nothing was written.
///
/// The two rules that need the host (a kind must be registered, a party must be a principal's
/// IRI) are [`check_for_host`]'s.
pub fn parse_declaration(turtle: &str) -> std::result::Result<Declaration, String> {
    let triples: Vec<Triple> = oxrdfio::RdfParser::from_format(oxrdfio::RdfFormat::Turtle)
        .for_slice(turtle.as_bytes())
        .map(|quad| quad.map(Triple::from))
        .collect::<std::result::Result<_, _>>()
        .map_err(|error| {
            nothing_written(format!(
                "the content is not Turtle a close condition can be read from ({error}); send \
                 one ledger:Condition with its ledger:requires."
            ))
        })?;
    let objects = |subject: &NamedOrBlankNode, predicate: &str| -> Vec<Term> {
        triples
            .iter()
            .filter(|t| &t.subject == subject && t.predicate.as_str() == predicate)
            .map(|t| t.object.clone())
            .collect()
    };
    let conditions: Vec<NamedOrBlankNode> = {
        let mut seen = Vec::new();
        for t in &triples {
            if t.predicate.as_str() == v::ext::TYPE
                && matches!(&t.object, Term::NamedNode(n) if n.as_str() == v::CONDITION_CLASS)
                && !seen.contains(&t.subject)
            {
                seen.push(t.subject.clone());
            }
        }
        seen
    };
    let condition =
        match conditions.as_slice() {
            [] => return Err(nothing_written(
                "the content declares no ledger:Condition; give one node of that type with its \
                 ledger:requires."
                    .to_string(),
            )),
            [one] => one.clone(),
            several => {
                return Err(nothing_written(format!(
                    "the content declares {} ledger:Condition nodes; an item has one close \
                 condition, so give one.",
                    several.len()
                )))
            }
        };
    let overridable = match objects(&condition, v::OVERRIDABLE).as_slice() {
        [] => None,
        [Term::Literal(l)] if l.datatype().as_str() == v::ext::XSD_BOOLEAN => match l.value() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => return Err(overridable_refusal()),
        },
        _ => return Err(overridable_refusal()),
    };
    let requires = objects(&condition, v::REQUIRES);
    if requires.is_empty() {
        return Err(nothing_written(
            "the condition has no requirement; give at least one with ledger:requires.".to_string(),
        ));
    }
    let mut requirements = Vec::with_capacity(requires.len());
    for (index, node) in requires.iter().enumerate() {
        let n = index + 1;
        let node: NamedOrBlankNode = match node {
            Term::NamedNode(named) => named.clone().into(),
            Term::BlankNode(blank) => blank.clone().into(),
            _ => {
                return Err(nothing_written(format!(
                    "requirement {n} is a literal; ledger:requires takes a requirement node \
                     with its rdfs:label and its parties."
                )))
            }
        };
        let label = match objects(&node, v::ext::LABEL).as_slice() {
            [] => {
                return Err(nothing_written(format!(
                    "requirement {n} has no rdfs:label; give its name in words."
                )))
            }
            [Term::Literal(l)]
                if l.datatype().as_str() == v::ext::XSD_STRING && !l.value().trim().is_empty() =>
            {
                l.value().trim().to_string()
            }
            [_] => {
                return Err(nothing_written(format!(
                    "requirement {n}'s rdfs:label must be a plain string of at least one \
                     character; give its name in words."
                )))
            }
            several => {
                return Err(nothing_written(format!(
                    "requirement {n} has {} rdfs:label values; give one.",
                    several.len()
                )))
            }
        };
        let links = objects(&node, v::PARTY_LINK);
        let principals = objects(&node, v::PARTY_PRINCIPAL);
        let labels = objects(&node, v::PARTY_LABEL);
        let minimums = objects(&node, v::MIN_PARTIES);
        if !links.is_empty() && !principals.is_empty() {
            return Err(nothing_written(format!(
                "requirement {n} has both ledger:partyLink and ledger:partyPrincipal; give one."
            )));
        }
        if links.is_empty() && principals.is_empty() {
            return Err(nothing_written(format!(
                "requirement {n} has neither ledger:partyLink nor ledger:partyPrincipal; give \
                 one."
            )));
        }
        if !labels.is_empty() && links.is_empty() {
            return Err(nothing_written(format!(
                "requirement {n} has ledger:partyLabel without ledger:partyLink; a label only \
                 narrows linked items, so give the link or drop the label."
            )));
        }
        if !minimums.is_empty() && links.is_empty() {
            return Err(nothing_written(format!(
                "requirement {n} has ledger:minParties beside ledger:partyPrincipal; every \
                 listed principal is needed, so give no minimum."
            )));
        }
        let parties = if links.is_empty() {
            let mut iris = Vec::with_capacity(principals.len());
            for principal in &principals {
                match principal {
                    Term::NamedNode(named) => {
                        if !iris.contains(&named.as_str().to_string()) {
                            iris.push(named.as_str().to_string());
                        }
                    }
                    _ => {
                        return Err(nothing_written(format!(
                            "requirement {n}'s ledger:partyPrincipal must be a principal's IRI, \
                             not a literal or a blank node."
                        )))
                    }
                }
            }
            Parties::Principals(iris)
        } else {
            let link = match links.as_slice() {
                [Term::NamedNode(named)] if PARTY_LINKS.contains(&named.as_str()) => {
                    named.as_str().to_string()
                }
                [one] => {
                    return Err(nothing_written(format!(
                        "requirement {n}'s ledger:partyLink is {one}; it accepts ledger:parent, \
                         ledger:related or ledger:blocks."
                    )))
                }
                several => {
                    return Err(nothing_written(format!(
                        "requirement {n} has {} ledger:partyLink values; give one of \
                         ledger:parent, ledger:related or ledger:blocks.",
                        several.len()
                    )))
                }
            };
            let label = match labels.as_slice() {
                [] => None,
                [Term::Literal(l)]
                    if l.datatype().as_str() == v::ext::XSD_STRING
                        && !l.value().is_empty()
                        && l.value().chars().all(is_label_char) =>
                {
                    Some(l.value().to_string())
                }
                [_] => {
                    return Err(nothing_written(format!(
                        "requirement {n}'s ledger:partyLabel must be one label: a plain string \
                         of the letters A-Z a-z 0-9 and `.` `_` `:` `-`."
                    )))
                }
                several => {
                    return Err(nothing_written(format!(
                        "requirement {n} has {} ledger:partyLabel values; give one.",
                        several.len()
                    )))
                }
            };
            Parties::Items { link, label }
        };
        let min_parties = match minimums.as_slice() {
            [] => None,
            [Term::Literal(l)] if l.datatype().as_str() == XSD_INTEGER => {
                match l.value().parse::<u64>() {
                    Ok(value) if value >= 1 => Some(value),
                    _ => return Err(min_refusal(n)),
                }
            }
            _ => return Err(min_refusal(n)),
        };
        let mut kinds = Vec::new();
        for kind in objects(&node, v::EVIDENCE_KIND) {
            match kind {
                Term::NamedNode(named) => {
                    if !kinds.contains(&named.as_str().to_string()) {
                        kinds.push(named.as_str().to_string());
                    }
                }
                _ => {
                    return Err(nothing_written(format!(
                        "requirement {n}'s ledger:evidenceKind must be an IRI, such as \
                         {KIND_PREFIX}github-pull."
                    )))
                }
            }
        }
        requirements.push(Requirement {
            label,
            parties,
            kinds,
            min_parties,
        });
    }
    Ok(Declaration {
        overridable,
        requirements,
    })
}

fn overridable_refusal() -> String {
    nothing_written(
        "ledger:overridable takes one xsd:boolean, true or false, and defaults to true."
            .to_string(),
    )
}

fn min_refusal(n: usize) -> String {
    nothing_written(format!(
        "requirement {n}'s ledger:minParties must be one positive integer, such as 3."
    ))
}

/// The label grammar, `[A-Za-z0-9._:-]` (ledger #2634).
fn is_label_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-')
}

/// The two rules that need the host: every kind registered here, and every principal party a
/// principal's IRI.
pub fn check_for_host(
    declaration: &Declaration,
    kinds: &[EvidenceKind],
) -> std::result::Result<(), String> {
    let registered: BTreeSet<String> = kinds.iter().map(EvidenceKind::iri).collect();
    for (index, requirement) in declaration.requirements.iter().enumerate() {
        let n = index + 1;
        for kind in &requirement.kinds {
            if !registered.contains(kind) {
                return Err(nothing_written(format!(
                    "requirement {n} names the evidence kind {kind}, which this host does not \
                     register; {}.",
                    registered_sentence(kinds)
                )));
            }
        }
        if let Parties::Principals(principals) = &requirement.parties {
            for principal in principals {
                if let Some(inner) = principal.strip_prefix(ikigai_core::PRINCIPAL_SCOPE_PREFIX) {
                    return Err(nothing_written(format!(
                        "requirement {n}'s party {principal} is a capability scope, not a \
                         principal; give the principal's own IRI, {inner}."
                    )));
                }
                if ikigai_core::principal_scope(principal).is_err() {
                    return Err(nothing_written(format!(
                        "requirement {n}'s party {principal} is not a principal's IRI; give the \
                         IRI a capability carries as its principal."
                    )));
                }
            }
        }
    }
    Ok(())
}

/// `it registers github-pull, github-commit and github-actions-run`, or that it registers none.
pub fn registered_sentence(kinds: &[EvidenceKind]) -> String {
    let names: Vec<&str> = kinds.iter().map(EvidenceKind::name).collect();
    if names.is_empty() {
        "it registers no evidence kinds".to_string()
    } else {
        format!("it registers {}", in_words(&names))
    }
}

/// `a`, `a and b`, `a, b and c`.
pub fn in_words(parts: &[&str]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Why a party in another ledger is missing when its mirror here was written by a release
/// before 0.27.9 (ledger #5136), and how to refresh it: `{party} is in the ledger cli, and its
/// mirror here was written by an older release, with no close reason or evidence; link it
/// again from cli to refresh the mirror`. `ledger` is the party's ledger's name, when known.
pub(crate) fn older_mirror_words(party: &str, ledger: Option<&str>) -> String {
    match ledger {
        Some(name) => format!(
            "{party} is in the ledger {name}, and its mirror here was written by an older \
             release, with no close reason or evidence; link it again from {name} to refresh \
             the mirror"
        ),
        None => format!(
            "{party} is in another ledger, and its mirror here was written by an older release, \
             with no close reason or evidence; link it again from its ledger to refresh the \
             mirror"
        ),
    }
}

/// The `why` of a party whose mirror an older release wrote.
pub(crate) const OLDER_MIRROR: &str = "mirror from an older release";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_kinds_match_their_examples() {
        let kinds = shipped_evidence_kinds();
        let by = |name: &str| kinds.iter().find(|k| k.name() == name).unwrap();
        assert!(by("github-pull").matches("https://github.com/a/b/pull/9"));
        assert!(!by("github-pull").matches("https://github.com/a/b/pull/9/files"));
        assert!(by("github-commit").matches("https://github.com/a/b/commit/abcdef1"));
        assert!(by("github-actions-run").matches("https://github.com/a/b/actions/runs/7/job/8"));
    }

    #[test]
    fn the_template_is_filled_and_its_pattern_renamed() {
        let kinds = shipped_evidence_kinds();
        let mut lists = Lists::default();
        lists.push("parties", "urn:x:party").unwrap();
        assert!(lists.push("elsewhere", "urn:x:party").is_err());
        let query =
            missing_query("urn:iki:ledger:graph:default", "urn:x:item", &kinds, &lists).unwrap();
        let placeholder = regex::Regex::new(r"\$[A-Z]").unwrap();
        assert!(!placeholder.is_match(&query), "{query}");
        assert!(query.contains("VALUES ?party { <urn:x:party> }"), "{query}");
        let pattern = missing_pattern("urn:x:item", &kinds, &lists).unwrap();
        assert!(!placeholder.is_match(&pattern), "{pattern}");
        assert!(pattern.contains("?condition_req"));
        assert!(!pattern.contains("?req "));
        assert!(!pattern.contains('#'));
    }
}
