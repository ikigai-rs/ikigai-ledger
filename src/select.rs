//! `urn:iki:ledger:next`: the ready set, the cycle refusal, and an answer that can say
//! why.
//!
//! # The shape
//!
//! 1. Load **every** open item — unfiltered and unbounded.
//! 2. Build the `blocks` graph over them and **refuse if it has a cycle**, naming the
//!    cycle — because a cycle makes the ready set silently empty, which is
//!    indistinguishable from a finished backlog.
//! 3. Compute leverage — how many open items each one transitively unblocks.
//! 4. Narrow to the caller's filters (level, labels, `about`), evaluated **in the query**
//!    by the same clauses `urn:iki:ledger:items` uses.
//! 5. Partition what is left: ready (not awaiting its dispatcher, unclaimed, not deferred,
//!    no open blocker) versus excluded, and keep the exclusion reasons — one per item, the
//!    first that applies in that order.
//! 6. Narrow to the caller's `drain=` and `state=`, which are judged against the ledger's
//!    lifecycle, so `urn:iki:ledger:next` applies them to the [`ReadySet`] (ledger #2865).
//! 7. Hand the ready set to the [`OrderingPolicy`].
//!
//! ⚠ **Steps 2 and 3 run over the whole ledger and steps 4 and 6 come after them, and that
//! order is the fix for two defects.** Until 0.2.1 the pool was loaded with the caller's
//! filters applied and through the listing's 500-row bound, and "blocked" was computed over
//! that pool. So a blocker that did not carry the filter's label was invisible and the item
//! it blocked was offered as ready; and with more than 500 open items the oldest fell out,
//! so an older p0 was never offered and an item whose blocker fell out was offered as
//! ready. Blocked, cyclic and leverage are facts about the ledger; a filter only chooses
//! which of the ledger's items you are asking about.
//!
//! ⚠ **Steps 3 and 4 are in Rust, not in SPARQL, and that is a choice.** The three
//! readiness predicates are perfectly expressible as query clauses — [`Filter`] has them,
//! and `urn:iki:ledger:items` uses them — but a query that filters them out cannot then
//! say *why not that one*, and "why not" is the question a selection gets asked. The cost
//! is that this reads every open item into memory once per call; at a backlog's scale
//! that is nothing, and the honest trigger for revisiting it is an open set large enough
//! that the read shows up, not a rule of thumb. `docs/next-profile.md` measured it (ledger
//! #5009): about 0.1 ms a cold call per open item, two thirds of it the readiness read.
//!
//! ⚠ **Selection OFFERS; it never authorizes.** `next` naming an item is an affordance.
//! Acting on it — claiming it, closing it, changing it — still requires the actor's own
//! capability, checked by the kernel at that action. Nothing here mints authority, and
//! nothing downstream should read a ranking as one.

use std::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "test-hooks")]
use std::sync::atomic::{AtomicUsize, Ordering};

use ikigai_core::{Error, Result};
use oxrdf::{Graph, NamedNode, Triple};
use sha2::{Digest, Sha256};

use crate::condition::{self, EvidenceKind};
use crate::ledger::Ledger;
use crate::lifecycle::{Lifecycle, LifecycleState, FILED};
use crate::model::{self, Filter, Item};
use crate::policy::{Candidate, OrderingPolicy, Ranked, SelectionInputs};
use crate::sparql::{self, StoreClient};
use crate::vocabulary as v;

/// The first missing row for an item with an unmet ready condition.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct ReadyMissing {
    /// The requirement IRI.
    pub requirement: String,
    /// The requirement's name in words.
    pub label: String,
    /// The item or principal that has not done its part, when there is one.
    pub party: Option<String>,
    /// The missing query's reason.
    pub why: String,
    /// The missing evidence kind, when the reason concerns evidence.
    pub kind: Option<String>,
}

struct Hold {
    first: ReadyMissing,
    words: String,
    open_parties: BTreeSet<String>,
}

/// The ready missing query yields both the first reason and the open parties that can form a
/// cycle. Other exclusions do not erase these edges from the cycle check.
async fn ready_holds(
    client: &StoreClient<'_, '_>,
    kinds: &[EvidenceKind],
) -> Result<BTreeMap<String, Hold>> {
    let query = condition::ready_missing_query(&client.ledger().graph(), None, kinds)?;
    let mut holds = BTreeMap::<String, Hold>::new();
    for row in client.select(&query).await? {
        let value = |name: &str| row.get(name).map(|b| b.value.clone());
        let (Some(item), Some(requirement), Some(why)) =
            (value("item"), value("req"), value("why"))
        else {
            continue;
        };
        let party = value("party");
        let hold = holds.entry(item).or_insert_with(|| {
            let label = value("requirementLabel").unwrap_or_else(|| requirement.clone());
            let kind = value("kind");
            let display = row
                .get("partyNumber")
                .and_then(|b| b.as_i64())
                .map(|n| client.ledger().number(n))
                .or_else(|| party.clone())
                .unwrap_or_default();
            let detail = match why.as_str() {
                "too few parties" => {
                    let minimum = row.get("minimum").and_then(|b| b.as_i64()).unwrap_or(1);
                    let noun = if minimum == 1 { "party" } else { "parties" };
                    format!("needs at least {minimum} linked {noun}")
                }
                "open" => format!("{display} is open"),
                "closed, not done" => format!("{display} is closed, not done"),
                "not acknowledged" => format!("{display} has not acknowledged"),
                "in another ledger" => {
                    let ledger = party
                        .as_deref()
                        .and_then(Ledger::of_subject)
                        .map(|l| format!("the ledger {}", l.name()))
                        .unwrap_or_else(|| "another ledger".to_string());
                    format!("{display} is in {ledger}; its close evidence is not mirrored here")
                }
                condition::OLDER_MIRROR => {
                    let ledger = party.as_deref().and_then(Ledger::of_subject);
                    condition::older_mirror_words(&display, ledger.as_ref().map(|l| l.name()))
                }
                "evidence missing" => match kind
                    .as_ref()
                    .and_then(|iri| kinds.iter().find(|k| k.iri() == *iri))
                {
                    Some(kind) => format!("{display} has not shown {}", kind.label()),
                    None => format!(
                        "evidence kind {} is not registered on this host",
                        kind.as_deref().unwrap_or_default()
                    ),
                },
                _ => why.clone(),
            };
            Hold {
                words: format!("{label}: {detail}")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                first: ReadyMissing {
                    requirement,
                    label,
                    party: party.clone(),
                    why: why.clone(),
                    kind,
                },
                open_parties: BTreeSet::new(),
            }
        });
        if why == "open" {
            if let Some(party) = party {
                hold.open_parties.insert(party);
            }
        }
    }
    Ok(holds)
}

/// Why the ready set would not offer an open item.
///
/// `#[non_exhaustive]` since 0.5.0, which added [`Excluded::LeaseExpired`]: a reason is the
/// kind of thing that keeps arriving.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Excluded {
    /// Someone holds it.
    Claimed(String),
    /// Someone held it on a lease that has run out. ★ Still excluded: an expired lease is
    /// never silently free, and `claim takeover=true from=<holder>` is the only way to take
    /// it — so this reason names the holder and when the lease ended, which is what the
    /// taker needs.
    LeaseExpired {
        /// Who held it.
        holder: String,
        /// When the lease ran out (ms since the epoch).
        expires: u64,
    },
    /// Handed back by its worker (`comment handback=true`) and waiting for the dispatcher to
    /// check the evidence and close it, or reject it (ledger #1199). Added in 0.8.0.
    AwaitingDispatcher,
    /// Its holder asked a question (`comment asks=true`) and waits, still holding its claim,
    /// for a person to answer it (ledger #5263): never "stalled", whatever its lease says.
    /// `holder` is the claim's holder, who asked. Added after 0.28.1; before, such an item
    /// was excluded as [`Excluded::AwaitingDispatcher`].
    AwaitingPerson {
        /// Who holds the claim and asked.
        holder: String,
    },
    /// Deliberately not now.
    Deferred,
    /// One or more open items block it.
    Blocked(Vec<i64>),
    /// An open item of ANOTHER ledger blocks it, by a link that ledger's `link-in` grant
    /// admitted (ledger #2829): `here` are this ledger's blockers, as for
    /// [`Excluded::Blocked`], and `elsewhere` the other ledgers' blocker IRIs, which is all
    /// this ledger knows of them. Added in 0.17.0.
    BlockedAcross {
        /// This ledger's open blockers, by number.
        here: Vec<i64>,
        /// The open blockers in other ledgers, by IRI, sorted.
        elsewhere: Vec<String>,
    },
    /// The item's ready condition does not hold.
    ReadyCondition {
        /// First missing row in requirement, party and kind order.
        missing: ReadyMissing,
        /// What is missing, in words.
        words: String,
    },
    /// Released while waiters were queued, and offered to the first of them until `ends`
    /// (ledger #4455): left out for everyone but that waiter, which `next waiter=` names.
    /// Added in 0.26.4.
    Offered {
        /// The waiter it is offered to, as the plain faces name it.
        waiter: String,
        /// When the offer ends (ms since the epoch).
        ends: u64,
    },
}

impl Excluded {
    /// Stable category used for exclusion counts across all faces.
    pub fn category(&self) -> &'static str {
        match self {
            Self::Claimed(_) => "claimed",
            Self::LeaseExpired { .. } => "lease-expired",
            Self::AwaitingDispatcher => "awaiting-dispatcher",
            Self::AwaitingPerson { .. } => "awaiting-person",
            Self::Deferred => "deferred",
            Self::Blocked(_) | Self::BlockedAcross { .. } => "blocked",
            Self::ReadyCondition { .. } => "ready-condition",
            Self::Offered { .. } => "offered",
        }
    }

    /// The sentence a human reads and the `ledger:reason` a graph carries, with blockers
    /// spelled as the DEFAULT ledger's numbers (`#12`).
    ///
    /// ⚠ Right only in the default ledger; [`Excluded::reason_in`] is the one to call.
    pub fn reason(&self) -> String {
        self.reason_in(&Ledger::default())
    }

    /// The same sentence with blockers in `ledger`'s own spelling — `acme#12` outside the
    /// default ledger. A bare `#12` names the default ledger's item, so printing it for
    /// `acme`'s blocker (as 0.2.1 did) named a different piece of work.
    pub fn reason_in(&self, ledger: &Ledger) -> String {
        match self {
            Excluded::Claimed(holder) => format!("claimed by {holder}"),
            Excluded::LeaseExpired { holder, expires } => format!(
                "lease expired: claimed by {holder} until {}",
                sparql::iso8601(*expires)
            ),
            Excluded::AwaitingDispatcher => "handed back, awaiting the dispatcher".to_string(),
            Excluded::AwaitingPerson { holder } => {
                format!("waiting on a person to answer a question from {holder}")
            }
            Excluded::Offered { waiter, ends } => {
                format!("offered to {waiter} until {}", sparql::iso8601(*ends))
            }
            Excluded::ReadyCondition { words, .. } => {
                format!("waiting on its ready condition: {words}")
            }
            Excluded::Deferred => "deferred".to_string(),
            Excluded::Blocked(numbers) => format!(
                "blocked by {}",
                numbers
                    .iter()
                    .map(|n| ledger.number(*n))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Excluded::BlockedAcross { here, elsewhere } => format!(
                "blocked by {}",
                here.iter()
                    .map(|n| ledger.number(*n))
                    .chain(elsewhere.iter().map(|iri| match Ledger::of_subject(iri) {
                        Some(there) => format!("{iri} in the ledger {}", there.name()),
                        None => iri.clone(),
                    }))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

/// The deterministic half: what is ready, what is not, and why not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadySet {
    /// The items a policy may order.
    pub ready: Vec<Item>,
    /// The open items the query refused to offer, with the reason.
    pub excluded: Vec<(Item, Excluded)>,
    /// Leverage per item IRI: how many open items it transitively unblocks.
    pub leverage: BTreeMap<String, (usize, usize)>,
    /// For each claimed item whose lease has run out but which is inside the grace after an
    /// answer (ledger #5301), when that grace ends: it is excluded as
    /// [`Excluded::Claimed`] until then. Added in 0.28.3.
    pub grace: BTreeMap<String, u64>,
}

impl ReadySet {
    /// Keep only the items whose one current state `admits` accepts: what `next drain=` and
    /// `next state=` ask. `leverage` keeps every item, because it is a fact about the ledger.
    ///
    /// ★ An item whose current state cannot be said is admitted by nothing: it holds several, or
    /// a value `lifecycle` does not declare, and the doctor reports it.
    pub(crate) fn in_states(
        mut self,
        lifecycle: &Lifecycle,
        admits: impl Fn(&LifecycleState) -> bool,
    ) -> ReadySet {
        let keep = |item: &Item| current_state(lifecycle, item).is_some_and(&admits);
        self.ready.retain(keep);
        self.excluded.retain(|(item, _)| keep(item));
        let excluded: BTreeSet<&str> = self.excluded.iter().map(|(i, _)| i.iri.as_str()).collect();
        self.grace.retain(|iri, _| excluded.contains(iri.as_str()));
        self
    }
}

/// The state `item` is in, compared by IRI: a name alone would match another lifecycle's state of
/// that name.
fn current_state<'l>(lifecycle: &'l Lifecycle, item: &Item) -> Option<&'l LifecycleState> {
    match item.state_values.as_slice() {
        [] => lifecycle.state(FILED),
        [one] if one.kind == "uri" => lifecycle.state_by_iri(&one.value),
        _ => None,
    }
}

/// Compute the ready set among the open items a filter admits. Blocks, condition holds, cycle
/// detection and leverage are computed over everything an admitted item depends on or unblocks,
/// never only the admitted ones; with no narrowing filter that is every open item. A `blocks`
/// cycle connected to no admitted item does not refuse a narrowed call (ledger #5111).
/// This entry point checks ready conditions with no registered evidence kinds.
///
/// # Errors
///
/// [`Error::Endpoint`] naming the cycle when the `blocks` graph over open items is not
/// a DAG. A cycle is not exotic — it is what happens when someone links carelessly — and
/// the alternative answer, "nothing is ready", is indistinguishable from having finished.
pub async fn ready(client: &StoreClient<'_, '_>, filter: &Filter) -> Result<ReadySet> {
    ready_inner(client, filter, None, false, &[]).await
}

/// [`ready`], judging leases at `now` (ms since the epoch, from the kernel's clock): a claim
/// whose lease has run out is excluded as [`Excluded::LeaseExpired`] rather than
/// [`Excluded::Claimed`]. It is excluded either way — an expired lease is never free.
pub async fn ready_at(client: &StoreClient<'_, '_>, filter: &Filter, now: u64) -> Result<ReadySet> {
    ready_inner(client, filter, Some(now), false, &[]).await
}

/// [`ready_at`] over full records, for an answer that shows every open item it read (the
/// JSON face renders each excluded item whole): reloading most of the ledger after a slim
/// read would cost more than reading it whole once.
pub async fn ready_full_at(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
    now: u64,
) -> Result<ReadySet> {
    ready_inner(client, filter, Some(now), true, &[]).await
}

/// The earliest moment, among the items `set` excluded as claimed, that a claim runs out
/// after `now` — the moment a ranking of `set` stops being true even if nothing is written,
/// because that exclusion's reason turns into `lease-expired`. A claim runs out at the later
/// of its lease and the grace after an answer ([`ReadySet::grace`], ledger #5301).
pub fn next_lease_expiry(set: &ReadySet, now: u64) -> Option<u64> {
    set.excluded
        .iter()
        .filter(|(_, why)| matches!(why, Excluded::Claimed(_)))
        .filter_map(|(item, _)| {
            let grace = set.grace.get(&item.iri).copied();
            item.lease_expires.map(|ends| ends.max(grace.unwrap_or(0)))
        })
        .filter(|expires| *expires > now)
        .min()
}

pub(crate) async fn ready_for_host(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
    now: u64,
    full: bool,
    kinds: &[EvidenceKind],
) -> Result<ReadySet> {
    ready_inner(client, filter, Some(now), full, kinds).await
}

async fn ready_inner(
    client: &StoreClient<'_, '_>,
    filter: &Filter,
    now: Option<u64>,
    full: bool,
    kinds: &[EvidenceKind],
) -> Result<ReadySet> {
    // ★ Blockers in other ledgers, from this ledger's own graph (ledger #2829): the mirror the
    // ledger keeps of each cross-ledger `blocks` says whether its subject is open, and that is
    // all a ledger reads of another.
    let elsewhere = open_blockers_elsewhere(client).await?;
    let mut holds = ready_holds(client, kinds).await?;
    // Which of them the caller asked about — the filter's own clauses, evaluated by the
    // store, so `labels=rust` means here what it means to `items`. `None` is "all of them".
    let mut narrowing = filter.clone();
    narrowing.status = model::Status::Open;
    // Readiness itself is evaluated below, in Rust, so the exclusions can be explained.
    narrowing.holder = model::Holder::Any;
    narrowing.deferred = model::Deferred::Include;
    let narrows = narrowing.kind.is_some()
        || !narrowing.labels.is_empty()
        || !narrowing.without.is_empty()
        || narrowing.about.is_some()
        || narrowing.parent.is_some()
        || narrowing.searches();
    let admitted = if narrows {
        Some(
            crate::text_index::narrowed(client, narrowing, |filter| async move {
                model::matching_iris(client, &filter).await
            })
            .await?,
        )
    } else {
        None
    };

    // ★ Only what readiness and the policies read unless `full` (ledger #3257); [`complete`]
    // reloads the items an answer shows. A narrowed `next` reads only the admitted items and
    // what deciding them needs (ledger #5111): [`narrowed_pool`].
    let pool = match &admitted {
        Some(admitted) if reads_narrowed_under(admitted.len(), cutoff()) => {
            #[cfg(feature = "test-hooks")]
            NARROWED_READS.fetch_add(1, Ordering::Relaxed);
            narrowed_pool(client, admitted, full, &holds).await?
        }
        wide => {
            #[cfg(feature = "test-hooks")]
            if wide.is_some() {
                WHOLE_READS.fetch_add(1, Ordering::Relaxed);
            }
            let open = if full {
                model::load_open_items(client).await?
            } else {
                model::load_open_for_readiness(client).await?
            };
            let universe: BTreeSet<String> = open.iter().map(|i| i.iri.clone()).collect();
            // Edges: blocker → blocked, restricted to open items. A closed blocker blocks
            // nothing, which is what makes closing an item the act that releases work.
            let edges = open
                .iter()
                .map(|item| {
                    let targets = item
                        .blocks
                        .iter()
                        .filter(|t| universe.contains(*t))
                        .cloned()
                        .collect();
                    (item.iri.clone(), targets)
                })
                .collect();
            // A filtered call checks cycles only where its admitted items reach, whichever
            // read it takes, so the answer never depends on the cutoff (ledger #5111).
            let (blocks_scope, waits_scope) = match wide {
                None => (None, None),
                Some(admitted) => {
                    let reverse = reverse_edges(&edges);
                    let blocks = blocks_scope_of(admitted, &edges, &reverse, Some(&universe));
                    let waits = holds
                        .values()
                        .any(|hold| !hold.open_parties.is_empty())
                        .then(|| {
                            reach_through(
                                admitted,
                                &edges,
                                &reverse,
                                &holds,
                                (true, false, true),
                                Some(&universe),
                            )
                        });
                    (Some(blocks), waits)
                }
            };
            Pool {
                open,
                universe,
                edges,
                blocks_scope,
                waits_scope,
            }
        }
    };
    let Pool {
        open,
        universe,
        edges: owned_edges,
        blocks_scope,
        waits_scope,
    } = pool;
    let open_iris: BTreeSet<&str> = universe.iter().map(String::as_str).collect();
    let mut numbers: BTreeMap<String, i64> =
        open.iter().map(|i| (i.iri.clone(), i.number)).collect();
    let edges: BTreeMap<&str, Vec<&str>> = owned_edges
        .iter()
        .map(|(from, to)| (from.as_str(), to.iter().map(String::as_str).collect()))
        .collect();

    // The cycle check covers the part of the graph an answer can depend on: all of it, or
    // what the admitted items reach.
    let cycle_graph: BTreeMap<&str, Vec<&str>> = match &blocks_scope {
        None => edges.clone(),
        Some(scope) => edges
            .iter()
            .filter(|(from, _)| scope.contains(**from))
            .map(|(from, to)| (*from, to.clone()))
            .collect(),
    };
    if let Some(cycle) = find_cycle(&cycle_graph) {
        let ledger = client.ledger();
        remember_numbers(client, &mut numbers, &cycle).await?;
        return Err(Error::Endpoint(format!(
            "the `blocks` graph has a cycle and the ready set cannot be computed: {}. \
             Refusing rather than answering \"nothing is ready\", which is \
             indistinguishable from a finished backlog. Break it with \
             `delete {} item=<a> content=<b> type=blocks`.",
            cycle
                .iter()
                .map(|iri| numbers
                    .get(iri.as_str())
                    .map(|n| ledger.number(*n))
                    .unwrap_or_else(|| iri.to_string()))
                .collect::<Vec<_>>()
                .join(" → "),
            ledger.resource("link")
        )));
    }

    if holds.values().any(|hold| !hold.open_parties.is_empty()) {
        // Walk in the direction of waiting: blocked → blocker and item → condition party.
        // Keep the blocks-only graph for blocker reasons and leverage.
        let mut waits: BTreeMap<&str, Vec<&str>> =
            open_iris.iter().map(|iri| (*iri, Vec::new())).collect();
        for (blocker, targets) in &edges {
            for target in targets {
                waits.entry(target).or_default().push(blocker);
            }
        }
        for (item, hold) in &holds {
            if open_iris.contains(item.as_str()) {
                waits.entry(item).or_default().extend(
                    hold.open_parties
                        .iter()
                        .map(String::as_str)
                        .filter(|party| open_iris.contains(party)),
                );
            }
        }
        for targets in waits.values_mut() {
            targets.sort_unstable();
            targets.dedup();
        }
        if let Some(scope) = &waits_scope {
            waits.retain(|node, _| scope.contains(*node));
        }
        if let Some(cycle) = find_cycle(&waits) {
            let ledger = client.ledger();
            remember_numbers(client, &mut numbers, &cycle).await?;
            let path = cycle
                .iter()
                .map(|iri| {
                    numbers
                        .get(iri.as_str())
                        .map(|n| ledger.number(*n))
                        .unwrap_or_else(|| iri.clone())
                })
                .collect::<Vec<_>>()
                .join(" waits for ");
            return Err(Error::Endpoint(format!(
                "the ready set cannot be computed because of a cycle through a ready condition: {path}. Remove a blocks link or change a ready condition in the cycle."
            )));
        }
    }

    let blockers: BTreeMap<String, Vec<i64>> = {
        let mut map: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        for (blocker, targets) in &edges {
            for target in targets {
                map.entry((*target).to_string())
                    .or_default()
                    .push(*numbers.get(*blocker).unwrap_or(&0));
            }
        }
        for list in map.values_mut() {
            list.sort_unstable();
        }
        map
    };

    // ★ Once for the whole graph, never one walk per item (ledger #1422): a walk per item is
    // quadratic on a chain, and a 10,000-item chain took 20 s against 0.25 s unlinked.
    let downstream = downstream_counts(&edges);
    let leverage: BTreeMap<String, (usize, usize)> = open
        .iter()
        .filter(|item| {
            admitted
                .as_ref()
                .is_none_or(|admitted| admitted.contains(&item.iri))
        })
        .map(|item| {
            let direct = edges
                .get(item.iri.as_str())
                .map(|t| t.len())
                .unwrap_or_default();
            let reach = downstream
                .get(item.iri.as_str())
                .copied()
                .unwrap_or_default();
            (item.iri.clone(), (reach, direct))
        })
        .collect();

    // The borrows of `open` end here, so the items can be moved into the partition below.
    drop(cycle_graph);
    drop(edges);
    drop(open_iris);

    // ★ The grace after an answer (ledger #5301), read only for the claims whose lease has run
    // out and that wait on nobody, so a ledger with none pays no query. The rule is
    // `model::answer_grace`, shared with the stalled view, the sweep and the doctor.
    let grace: BTreeMap<String, u64> = match now {
        Some(now) => {
            let run_out: Vec<&str> = open
                .iter()
                .filter(|item| {
                    item.awaiting.is_none()
                        && item.claimed_by.is_some()
                        && item.lease_expires.is_some_and(|ends| ends <= now)
                        && admitted
                            .as_ref()
                            .is_none_or(|admitted| admitted.contains(&item.iri))
                })
                .map(|item| item.iri.as_str())
                .collect();
            if run_out.is_empty() {
                BTreeMap::new()
            } else {
                let mut ends = model::grace_ends(client, run_out).await?;
                ends.retain(|_, ends| *ends > now);
                ends
            }
        }
        None => BTreeMap::new(),
    };

    let mut ready = Vec::new();
    let mut excluded = Vec::new();
    for item in open {
        if admitted
            .as_ref()
            .is_some_and(|admitted| !admitted.contains(&item.iri))
        {
            continue;
        }
        // ★ The hand-back FIRST, before the claim (ledger #1455). A worker that hands back
        // without releasing still holds the claim, and through 0.11.1 the reason given was
        // "claimed by" the worker: true, and not what anyone should act on. Awaiting the
        // dispatcher is the state the dispatcher acts on, and it outlasts the claim (a
        // release leaves it), so the reason does not change when the worker lets go.
        let why = if let (Some(crate::vocabulary::iri::AWAITING_PERSON), Some(holder)) =
            (item.awaiting.as_deref(), item.claimed_by.as_ref())
        {
            // A question waits for a person (ledger #5263), whatever the lease says: the
            // holder ended its run and renews on resume, so it is neither claimed-and-working
            // nor lease-expired. Without a holder (a wait an older host's release left) it
            // falls through to the reason below.
            Some(Excluded::AwaitingPerson {
                holder: holder.clone(),
            })
        } else if item.awaiting.is_some() {
            // ★ Any other `ledger:awaiting` value: an item waiting on someone is not ready
            // for a worker, whoever the out-of-band write named.
            Some(Excluded::AwaitingDispatcher)
        } else if let Some(holder) = item.claimed_by.clone() {
            match (now, item.lease_expires) {
                // Inside the grace after an answer it is still `claimed` (ledger #5301).
                (Some(now), Some(expires)) if expires <= now && !grace.contains_key(&item.iri) => {
                    Some(Excluded::LeaseExpired { holder, expires })
                }
                _ => Some(Excluded::Claimed(holder)),
            }
        } else if item.deferred {
            Some(Excluded::Deferred)
        } else if let Some(iris) = elsewhere.get(&item.iri) {
            Some(Excluded::BlockedAcross {
                here: blockers.get(&item.iri).cloned().unwrap_or_default(),
                elsewhere: iris.clone(),
            })
        } else {
            blockers
                .get(&item.iri)
                .map(|numbers| Excluded::Blocked(numbers.clone()))
                .or_else(|| {
                    holds
                        .remove(&item.iri)
                        .map(|hold| Excluded::ReadyCondition {
                            missing: hold.first,
                            words: hold.words,
                        })
                })
        };
        match why {
            Some(why) => excluded.push((item, why)),
            None => ready.push(item),
        }
    }
    Ok(ReadySet {
        ready,
        excluded,
        leverage,
        grace,
    })
}

/// What a ready set is computed over: the open items read, and the graph among the open
/// items it must know of.
struct Pool {
    /// The open items read, in the order [`model::load_open_for_readiness`] gives them.
    open: Vec<Item>,
    /// Every open item the graph below names, read or not.
    universe: BTreeSet<String>,
    /// Blocker → blocked, among `universe`.
    edges: BTreeMap<String, Vec<String>>,
    /// The nodes the `blocks` cycle check covers; `None`, all of them.
    blocks_scope: Option<BTreeSet<String>>,
    /// The nodes the ready-condition cycle check covers; `None`, all of them.
    waits_scope: Option<BTreeSet<String>>,
}

/// The pool for a narrowed `next` (ledger #5111): the admitted items in the form the answer
/// needs, the open items that block them (read as items, for their numbers), and the part of
/// the graph the answer depends on, whose members are only asked whether they are open.
async fn narrowed_pool(
    client: &StoreClient<'_, '_>,
    admitted: &BTreeSet<String>,
    full: bool,
    holds: &BTreeMap<String, Hold>,
) -> Result<Pool> {
    let all = model::blocks_edges(client).await?;
    let reverse = reverse_edges(&all);
    let waiting = holds.values().any(|hold| !hold.open_parties.is_empty());
    // A superset, through closed items too: whether each is open is asked once, below.
    let blocks_reach =
        |open: Option<&BTreeSet<String>>| blocks_scope_of(admitted, &all, &reverse, open);
    let reach = |open: Option<&BTreeSet<String>>| {
        reach_through(admitted, &all, &reverse, holds, (true, false, true), open)
    };
    let mut wanted = blocks_reach(None);
    if waiting {
        wanted.extend(reach(None));
    }
    let open_set = model::open_among(client, &wanted).await?;
    let universe: BTreeSet<String> = open_set;
    let edges: BTreeMap<String, Vec<String>> = universe
        .iter()
        .map(|from| {
            let targets = all
                .get(from)
                .into_iter()
                .flatten()
                .filter(|to| universe.contains(*to))
                .cloned()
                .collect();
            (from.clone(), targets)
        })
        .collect();
    let admitted_open: Vec<String> = admitted
        .iter()
        .filter(|iri| universe.contains(*iri))
        .cloned()
        .collect();
    // The blockers read beside the admitted items: open, and directly blocking one of them.
    let mut blockers: BTreeSet<String> = BTreeSet::new();
    for item in &admitted_open {
        for from in reverse.get(item.as_str()).into_iter().flatten() {
            if universe.contains(*from) && !admitted.contains(*from) {
                blockers.insert((*from).to_string());
            }
        }
    }
    let blockers: Vec<String> = blockers.into_iter().collect();
    let mut open = if full {
        model::load_open_items_of(client, &admitted_open).await?
    } else {
        model::load_open_for_readiness_of(client, &admitted_open).await?
    };
    open.extend(model::load_open_for_readiness_of(client, &blockers).await?);
    // One order over both reads, as the whole-ledger read gives it.
    model::sort_items_newest_first(&mut open);
    let blocks_scope = blocks_reach(Some(&universe));
    let waits_scope = waiting.then(|| reach(Some(&universe)));
    Ok(Pool {
        open,
        universe,
        edges,
        blocks_scope: Some(blocks_scope),
        waits_scope,
    })
}

/// Blocked → blockers, from blocker → blocked.
fn reverse_edges<V: AsRef<[String]>>(all: &BTreeMap<String, V>) -> BTreeMap<&str, Vec<&str>> {
    let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (from, targets) in all {
        for to in targets.as_ref() {
            reverse.entry(to).or_default().push(from);
        }
    }
    reverse
}

/// The nodes reached from `admitted`. `(up, down, parties)`: `up` walks to blockers, `down` to
/// what an item blocks, `parties` to the open parties of a ready condition. With `open`, only
/// through open items.
fn reach_through(
    admitted: &BTreeSet<String>,
    all: &BTreeMap<String, Vec<String>>,
    reverse: &BTreeMap<&str, Vec<&str>>,
    holds: &BTreeMap<String, Hold>,
    (up, down, parties): (bool, bool, bool),
    open: Option<&BTreeSet<String>>,
) -> BTreeSet<String> {
    let live = |iri: &str| open.is_none_or(|open| open.contains(iri));
    let mut seen: BTreeSet<String> = admitted.iter().cloned().collect();
    let mut stack: Vec<&str> = admitted.iter().map(String::as_str).collect();
    while let Some(node) = stack.pop() {
        let mut next: Vec<&str> = Vec::new();
        if up {
            next.extend(reverse.get(node).into_iter().flatten().copied());
        }
        if parties {
            if let Some(hold) = holds.get(node) {
                next.extend(hold.open_parties.iter().map(String::as_str));
            }
        }
        if down {
            next.extend(all.get(node).into_iter().flatten().map(String::as_str));
        }
        for to in next {
            if live(to) && !seen.contains(to) {
                seen.insert(to.to_string());
                stack.push(to);
            }
        }
    }
    seen
}

/// What a `blocks` cycle can change an answer through: the ancestors and descendants of the
/// admitted items (a cycle node that reaches one, or is reached from one, is itself one of
/// them).
fn blocks_scope_of(
    admitted: &BTreeSet<String>,
    all: &BTreeMap<String, Vec<String>>,
    reverse: &BTreeMap<&str, Vec<&str>>,
    open: Option<&BTreeSet<String>>,
) -> BTreeSet<String> {
    let none = BTreeMap::new();
    let mut scope = reach_through(admitted, all, reverse, &none, (true, false, false), open);
    scope.extend(reach_through(
        admitted,
        all,
        reverse,
        &none,
        (false, true, false),
        open,
    ));
    scope
}

/// The most admitted items a filtered `next` reads by name: an absolute count, because the
/// narrowed read's cost grows with the admitted items it names in `VALUES` lists, and the
/// whole-ledger read's with the ledger. Above it, a filtered `next` takes the whole-ledger read
/// (0.27.8's), and the answer is the same either way.
///
/// ★ Why 500, and why a count (`docs/next-profile.md`, "The cutoff", the fixed-count rows
/// `n500` to `n2000` at "5000 open, 1 closed per open" and "20000 open, 1 closed per open";
/// B is the merge base 7fa1c5d, N this build forced narrowed):
/// - 500 admitted is faster narrowed at both sizes on both faces: at 5,000 open, plain 137.8 ms
///   against 400.6 (B), JSON 148.5 against 779.5; at 20,000 open, plain 302.5 against 1,710.6,
///   JSON 328.7 against 3,831.2.
/// - 750 admitted is still faster narrowed (5,000 open: plain 804.0 against 958.9; 20,000:
///   3,847.7 against 4,950.5), but by less than at 500.
/// - 1,000 admitted is SLOWER narrowed on the plain face at 5,000 open (1,043.9 against 964.6,
///   +8%), level at 5,000 × 4 (+0.3%) and at 20,000 (−0.7%, −3.3% with four closed per open;
///   −21% on the 5% row); 1,500 is slower on both faces at both 5,000-open sizes. So the plain
///   crossover is between 750 and 1,000 admitted at 5,000 open and at or above 1,000 at 20,000
///   open: it moves little, and upward, with the ledger's size. An absolute count below the
///   smallest measured crossover is therefore safe at every measured size, and a fraction of
///   the open items would have to differ by size (about 18% at 5,000, about 5% at 20,000).
///   That is why the cutoff is an absolute count.
///
/// The plain face above 500 ranked items also reloads every open item (`model::complete`,
/// `COMPLETE_BY_PAGE`), in the merge base and here alike, so plain times at 750 admitted and
/// above carry a cost linear in the ledger that the JSON face does not (`docs/next-profile.md`).
///
/// The same holds with four closed items per open one (rows "5000 open, 4 closed per open"):
/// 500 admitted is faster narrowed (plain 172.3 against 661.9, JSON 186.5 against 2,111.6),
/// 750 still faster (plain 2,119.1 against 2,415.6), 1,000 level on the plain face (2,411.4
/// against 2,404.2) and 1,500 slower on both faces. At "20000 open, 4 closed per open", 500
/// is faster narrowed (plain 410.0 against 2,946.5, JSON 451.7 against 12,081.2) and so are 750
/// and 1,000; its 1,500 and 2,000 narrowed reads were not timed.
///
/// The noise between two passes in opposite orders was at most 5.5% for any cell over 100 ms,
/// so the +8% at 1,000 is real. 750 is faster beyond that noise at both sizes, but the rule
/// for raising the cutoff was that 1,000 be faster at every size, and it is not; so it stays at
/// 500: 500 and 750 were both faster narrowed on both faces at every measured size, and the
/// cutoff stays at 500 because the rule allowed raising it only if 1,000 were faster at every
/// size, and it was not.
const NARROW_MAX_ADMITTED: usize = 500;

/// Whether a filter admitting `admitted` items gets the narrowed reads (`true`) or the
/// whole-ledger read (`false`) under a cutoff of `cutoff` admitted items.
fn reads_narrowed_under(admitted: usize, cutoff: usize) -> bool {
    admitted <= cutoff
}

/// The cutoff in force: [`NARROW_MAX_ADMITTED`].
#[cfg(not(feature = "test-hooks"))]
fn cutoff() -> usize {
    NARROW_MAX_ADMITTED
}

/// The cutoff in force: [`NARROW_MAX_ADMITTED`], or what a test or the profile set.
#[cfg(feature = "test-hooks")]
fn cutoff() -> usize {
    match CUTOFF_FOR_TESTS.load(Ordering::Relaxed) {
        usize::MAX => NARROW_MAX_ADMITTED,
        cutoff => cutoff,
    }
}

/// ⚠ Test hooks, compiled only under the non-default `test-hooks` feature (this crate's own
/// tests enable it through a self dev-dependency). Each sets or reads a process-wide static, so
/// in a host one call would change every ledger; a default build has none of them and counts
/// nothing.
#[cfg(feature = "test-hooks")]
pub mod test_hooks {
    use super::{AtomicUsize, Ordering};

    pub(super) static CUTOFF_FOR_TESTS: AtomicUsize = AtomicUsize::new(usize::MAX);
    pub(super) static NARROWED_READS: AtomicUsize = AtomicUsize::new(0);
    pub(super) static WHOLE_READS: AtomicUsize = AtomicUsize::new(0);

    /// Whether the list of ledgers also runs the whole readiness read for each row and
    /// compares it with the count from small reads (ledger #5467).
    pub static COMPARE_READY: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    /// How many rows were compared.
    pub static READY_COMPARED: AtomicUsize = AtomicUsize::new(0);
    /// How many of the compared rows took the small reads.
    pub static READY_SMALL: AtomicUsize = AtomicUsize::new(0);
    /// How many of those had an instant at which an offer changes the count.
    pub static READY_WITH_DEADLINE: AtomicUsize = AtomicUsize::new(0);
    /// How many `next` calls took the short path (ledger #5114).
    pub static SHORT_NEXTS: AtomicUsize = AtomicUsize::new(0);
    /// Whether `next` keeps the whole read even where the short path applies, so a test can
    /// compare the two answers in one build (ledger #5114). Process-wide.
    pub static NO_SHORT_NEXT: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    /// Every disagreement found, in words.
    pub static READY_MISMATCHES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    /// Whether a filter admitting `admitted` items gets the narrowed reads under `cutoff`.
    pub fn reads_narrowed_under(admitted: usize, cutoff: usize) -> bool {
        super::reads_narrowed_under(admitted, cutoff)
    }

    /// Use `cutoff` admitted items instead of the shipped cutoff (`None` restores it).
    pub fn set_cutoff_for_tests(cutoff: Option<usize>) {
        CUTOFF_FOR_TESTS.store(cutoff.unwrap_or(usize::MAX), Ordering::Relaxed);
    }

    /// The cutoff in force.
    pub fn narrow_cutoff() -> usize {
        super::cutoff()
    }

    /// How many filtered calls took the narrowed reads and how many the whole-ledger read,
    /// since the process began.
    pub fn filtered_reads_for_tests() -> (usize, usize) {
        (
            NARROWED_READS.load(Ordering::Relaxed),
            WHOLE_READS.load(Ordering::Relaxed),
        )
    }
}
#[cfg(feature = "test-hooks")]
use test_hooks::{CUTOFF_FOR_TESTS, NARROWED_READS, WHOLE_READS};

/// The numbers of the items on `cycle` that were not read, so the refusal names them as the
/// whole-ledger one does.
async fn remember_numbers(
    client: &StoreClient<'_, '_>,
    numbers: &mut BTreeMap<String, i64>,
    cycle: &[String],
) -> Result<()> {
    let missing: Vec<String> = cycle
        .iter()
        .filter(|iri| !numbers.contains_key(*iri))
        .cloned()
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    for item in model::load_open_for_readiness_of(client, &missing).await? {
        numbers.insert(item.iri, item.number);
    }
    Ok(())
}

/// How many items of this ledger are ready, before offers, and which open items are held back
/// (ledger #5503): what [`ready_for_host`] with no filter leaves ready, counted as the open
/// subjects less the open subjects held back, from small reads that load no item's fields.
///
/// ★ **Why.** The list of ledgers needs only how many items are ready. Ledger #5467 read one
/// IRI for every open item only to subtract from that list; these reads count the open
/// subjects and fetch only the exceptions:
/// - the open subjects `model::listed_pattern` leaves out (no number, no title, not typed
///   Item): a UNION of three `MINUS`, each cheap, where one `MINUS` over the joined pattern
///   cost more than the three together;
/// - open and claimed or awaiting; open and `deferred` (only `true` holds back);
/// - `blocks` links whose two ends are open, of which the well-formed pairs feed the cycle
///   check and hold back their target;
/// - the items an open item of another ledger blocks, open only;
/// - the ready conditions, read only when the graph has a `ledger:readyWhen`.
///
/// "Open" is a `FILTER EXISTS` on each exception, never a joined pattern: joined, the store
/// reads every open item again.
///
/// `None` when the whole read must decide: a `blocks` cycle among open items or a ready
/// condition with an open party (the whole read refuses in its own words, or walks the
/// waits), or an open item with more than one `deferred` value (the whole read takes the one
/// the store gives first). The caller then calls the whole read.
///
/// An item with both an open and a closed status (a hand edit) is open here and open to the
/// whole read too, which prefers `open` among one subject's statuses (`model::prefer`, ledger
/// #5112), so it needs no fallback (`tests/ledgers_ready_oracle.rs`).
///
/// ⚠ Not one `COUNT` with a `NOT EXISTS` for each reason: tried in review (ledger #5467), it
/// took 13.7 s.
pub(crate) async fn ready_exceptions(
    client: &StoreClient<'_, '_>,
    kinds: &[EvidenceKind],
) -> Result<Option<ReadyCount>> {
    let open_exists = format!("FILTER EXISTS {{ ?item <{}> <{}> }}", v::STATUS, v::OPEN);
    let items = |rows: Vec<sparql::Row>| -> BTreeSet<String> {
        rows.into_iter()
            .filter_map(|mut row| Some(row.remove("item")?.value))
            .collect()
    };
    // Ready conditions only where the graph declares one: most ledgers have none.
    let declared = client
        .select(&format!(
            "SELECT ?item WHERE {{ {} }} LIMIT 1",
            client.in_graph(&format!("?item <{}> ?condition .", v::READY_WHEN))
        ))
        .await?;
    let holds = if declared.is_empty() {
        BTreeMap::new()
    } else {
        ready_holds(client, kinds).await?
    };
    if holds.values().any(|hold| !hold.open_parties.is_empty()) {
        return Ok(None);
    }
    let open = client
        .select(&format!(
            "SELECT (COUNT(DISTINCT ?item) AS ?n) WHERE {{ {} }}",
            client.in_graph(&format!("?item <{}> <{}> .", v::STATUS, v::OPEN))
        ))
        .await?
        .first()
        .and_then(|row| row.get("n"))
        .and_then(|n| n.as_i64())
        .unwrap_or(0)
        .max(0) as usize;
    if open == 0 {
        return Ok(Some(ReadyCount {
            ready: 0,
            held: BTreeSet::new(),
        }));
    }
    // The open subjects `listed_pattern` leaves out: the whole read never loads them.
    let opened = format!("?item <{}> <{}> .", v::STATUS, v::OPEN);
    let unlisted = items(
        client
            .select(&format!(
                "SELECT DISTINCT ?item WHERE {{ {} }}",
                client.in_graph(&format!(
                    "{{ {opened} MINUS {{ ?item <{}> ?number }} }} UNION \
                     {{ {opened} MINUS {{ ?item <{}> ?title }} }} UNION \
                     {{ {opened} MINUS {{ ?item <{}> <{}> }} }}",
                    v::NUMBER,
                    v::ext::TITLE,
                    v::ext::TYPE,
                    v::ITEM_CLASS,
                ))
            ))
            .await?,
    );
    let edges = client
        .select(&format!(
            "SELECT ?item ?o WHERE {{ {} }}",
            client.in_graph(&format!(
                "?item <{blocks}> ?o . {open_exists} \
                 FILTER EXISTS {{ ?o <{status}> <{open}> }}",
                blocks = v::BLOCKS,
                status = v::STATUS,
                open = v::OPEN,
            ))
        ))
        .await?;
    let mut among: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in &edges {
        if let (Some(from), Some(to)) = (row.get("item"), row.get("o")) {
            if !unlisted.contains(&from.value) && !unlisted.contains(&to.value) {
                among
                    .entry(from.value.clone())
                    .or_default()
                    .push(to.value.clone());
            }
        }
    }
    for targets in among.values_mut() {
        targets.sort_unstable();
        targets.dedup();
    }
    let borrowed: BTreeMap<&str, Vec<&str>> = among
        .iter()
        .map(|(from, to)| (from.as_str(), to.iter().map(String::as_str).collect()))
        .collect();
    if find_cycle(&borrowed).is_some() {
        return Ok(None);
    }
    let mut deferred: BTreeMap<String, Option<String>> = BTreeMap::new();
    for mut row in client
        .select(&format!(
            "SELECT ?item ?d WHERE {{ {} }}",
            client.in_graph(&format!("?item <{}> ?d . {open_exists}", v::DEFERRED))
        ))
        .await?
    {
        let Some(item) = row.remove("item").map(|b| b.value) else {
            continue;
        };
        if deferred
            .insert(item, row.remove("d").map(|b| b.value))
            .is_some()
        {
            return Ok(None);
        }
    }
    // Claimed (a lease run out or not: both leave the item out) or awaiting anyone.
    let mut held = items(
        client
            .select(&format!(
                "SELECT DISTINCT ?item WHERE {{ {} }}",
                client.in_graph(&format!(
                    "{{ ?item <{}> ?c }} UNION {{ ?item <{}> ?a }} {open_exists}",
                    v::CLAIMED_BY,
                    v::AWAITING,
                ))
            ))
            .await?,
    );
    held.extend(
        deferred
            .into_iter()
            .filter(|(_, d)| d.as_deref() == Some("true"))
            .map(|(item, _)| item),
    );
    held.extend(among.into_values().flatten());
    // Blocked from another ledger: present mirrors whose subject is open, onto an open item.
    held.extend(items(
        client
            .select(&format!(
                "SELECT DISTINCT ?item WHERE {{ {} }}",
                client.in_graph(&format!(
                    "?mirror <{}> <{}> ; <{}> <{}> ; <{}> ?item ; <{}> ?subject ; <{}> true ; \
                     <{}> true . {open_exists}",
                    v::ext::TYPE,
                    v::MIRROR_CLASS,
                    v::LINK_TYPE,
                    v::BLOCKS,
                    v::ON_ITEM,
                    v::MIRROR_OF,
                    v::SUBJECT_OPEN,
                    v::LINK_PRESENT
                ))
            ))
            .await?,
    ));
    held.extend(unlisted);
    // The ready conditions' query starts from `?item ledger:status ledger:open`, so every
    // subject it holds back is open: no lookup (one cost 290 ms with a condition on 1 in 10).
    held.extend(holds.into_keys());
    Ok(Some(ReadyCount {
        ready: open.saturating_sub(held.len()),
        held,
    }))
}

/// [`next_lease_expiry`] of the ready set an unfiltered whole read would give at `now`, read
/// from the open claimed items alone (ledger #5114): when a running lease, or the grace after
/// an answer, ends and turns a `claimed` exclusion into `lease-expired`. The same rule as
/// [`ready_inner`]: an item awaiting anyone is not `claimed`, and the grace is read only for
/// the claims whose lease has run out.
pub(crate) async fn claimed_lease_expiry(
    client: &StoreClient<'_, '_>,
    now: u64,
) -> Result<Option<u64>> {
    let claimed: Vec<String> = client
        .select(&format!(
            "SELECT DISTINCT ?item WHERE {{ {} }}",
            client.in_graph(&format!(
                "?item <{}> ?c . FILTER EXISTS {{ ?item <{}> <{}> }}",
                v::CLAIMED_BY,
                v::STATUS,
                v::OPEN
            ))
        ))
        .await?
        .into_iter()
        .filter_map(|mut row| Some(row.remove("item")?.value))
        .collect();
    if claimed.is_empty() {
        return Ok(None);
    }
    let items: Vec<Item> = model::load_open_for_readiness_of(client, &claimed)
        .await?
        .into_iter()
        .filter(|item| item.awaiting.is_none() && item.claimed_by.is_some())
        .collect();
    let run_out: Vec<&str> = items
        .iter()
        .filter(|item| item.lease_expires.is_some_and(|ends| ends <= now))
        .map(|item| item.iri.as_str())
        .collect();
    let grace = if run_out.is_empty() {
        BTreeMap::new()
    } else {
        let mut ends = model::grace_ends(client, run_out).await?;
        ends.retain(|_, ends| *ends > now);
        ends
    };
    let excluded = items
        .into_iter()
        .filter_map(|item| {
            let holder = item.claimed_by.clone()?;
            let why = match item.lease_expires {
                Some(expires) if expires <= now && !grace.contains_key(&item.iri) => {
                    Excluded::LeaseExpired { holder, expires }
                }
                _ => Excluded::Claimed(holder),
            };
            Some((item, why))
        })
        .collect();
    Ok(next_lease_expiry(
        &ReadySet {
            ready: Vec::new(),
            excluded,
            leverage: BTreeMap::new(),
            grace,
        },
        now,
    ))
}

/// What [`ready_exceptions`] found: how many items are ready, before offers, and the open
/// subjects held back. A subject is ready when it is open and not in `held`.
pub(crate) struct ReadyCount {
    /// How many open subjects are not held back.
    pub ready: usize,
    /// The open subjects held back, each open.
    pub held: BTreeSet<String>,
}

/// Which of `iris` have an open status in this ledger's graph.
pub(crate) async fn open_among<S: AsRef<str>>(
    client: &StoreClient<'_, '_>,
    iris: impl IntoIterator<Item = S>,
) -> Result<BTreeSet<String>> {
    let mut open = BTreeSet::new();
    for list in model::values_lists(iris)? {
        for mut row in client
            .select(&format!(
                "SELECT DISTINCT ?item WHERE {{ {} }}",
                client.in_graph(&format!(
                    "VALUES ?item {{ {list} }} ?item <{}> <{}> .",
                    v::STATUS,
                    v::OPEN
                ))
            ))
            .await?
        {
            if let Some(item) = row.remove("item") {
                open.insert(item.value);
            }
        }
    }
    Ok(open)
}

/// Every item of this ledger an open item of another ledger blocks, with those blockers'
/// IRIs, sorted: the present mirrors whose subject is open.
async fn open_blockers_elsewhere(
    client: &StoreClient<'_, '_>,
) -> Result<BTreeMap<String, Vec<String>>> {
    let rows = client
        .select(&format!(
            "SELECT ?item ?subject WHERE {{ {} }} ORDER BY ?item ?subject",
            client.in_graph(&format!(
                "?mirror <{}> <{}> ; <{}> <{}> ; <{}> ?item ; <{}> ?subject ; <{}> true ; \
                 <{}> true .",
                v::ext::TYPE,
                v::MIRROR_CLASS,
                v::LINK_TYPE,
                v::BLOCKS,
                v::ON_ITEM,
                v::MIRROR_OF,
                v::SUBJECT_OPEN,
                v::LINK_PRESENT
            ))
        ))
        .await?;
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in &rows {
        if let (Some(item), Some(subject)) = (row.get("item"), row.get("subject")) {
            map.entry(item.value.clone())
                .or_default()
                .push(subject.value.clone());
        }
    }
    Ok(map)
}

/// One run of `next`: which policy, over what, in what order, and what it refused.
#[derive(Debug, Clone)]
pub struct Selection {
    /// The ledger this selection is over. A selection is only true of one ledger, and
    /// its skolemized IRI carries the name so two ledgers' selections never collide.
    pub ledger: Ledger,
    /// The policy that ranked it.
    pub policy: String,
    /// What that policy weighs, in order.
    pub weighs: Vec<String>,
    /// When this ran (ms since the epoch) — a selection is only true of its moment.
    pub generated_at: u64,
    /// The ranking, best first, paired with the item.
    pub ranked: Vec<(Ranked, Item)>,
    /// How many items were ready before the limit was applied.
    pub ready_count: usize,
    /// The open items the ready query refused, with reasons.
    pub excluded: Vec<(Item, Excluded)>,
}

/// Rank a ready set. `limit` is applied **after** ranking, never before — kata's
/// `ready --limit N` truncates by recency and then ranks, so "the highest-priority ready
/// issue" silently means "the best of the N most recently touched".
pub fn rank(
    ledger: &Ledger,
    set: ReadySet,
    policy: &dyn OrderingPolicy,
    now: u64,
    limit: usize,
) -> Selection {
    let candidates = candidates(&set);
    let ready_count = candidates.len();
    let by_iri: BTreeMap<String, Item> = set
        .ready
        .into_iter()
        .map(|item| (item.iri.clone(), item))
        .collect();
    let ranked = policy
        .order(&SelectionInputs { candidates, now })
        .into_iter()
        .filter_map(|r| by_iri.get(&r.iri).cloned().map(|item| (r, item)))
        .take(if limit == 0 { usize::MAX } else { limit })
        .collect();
    Selection {
        ledger: ledger.clone(),
        policy: policy.name().to_string(),
        weighs: policy.weighs().into_iter().map(str::to_string).collect(),
        generated_at: now,
        ranked,
        ready_count,
        excluded: set.excluded,
    }
}

/// Reload in full the items `selection` ranks: the ready set is computed over records
/// slimmed to what readiness reads ([`model::load_open_for_readiness`]), so a ranked item is
/// complete only once this has run. The excluded items are only named, by number.
pub async fn complete(client: &StoreClient<'_, '_>, selection: &mut Selection) -> Result<()> {
    let mut shown: Vec<Item> = selection
        .ranked
        .iter()
        .map(|(_, item)| item.clone())
        .collect();
    model::complete(client, &mut shown).await?;
    for ((_, item), full) in selection.ranked.iter_mut().zip(shown) {
        *item = full;
    }
    Ok(())
}

/// What a policy is handed for a ready set.
fn candidates(set: &ReadySet) -> Vec<Candidate> {
    set.ready
        .iter()
        .map(|item| {
            let (leverage, blocks_direct) = set.leverage.get(&item.iri).copied().unwrap_or((0, 0));
            Candidate {
                iri: item.iri.clone(),
                number: item.number,
                title: item.title.clone(),
                kind: item.kind.clone(),
                priority: item.priority,
                created: item.created,
                modified: item.modified,
                labels: item.labels.clone(),
                about: item.about.clone(),
                leverage,
                blocks_direct,
            }
        })
        .collect()
}

/// Until when a ranking of `set` by `policy` at `now` stays true while the ledger does
/// not change — [`OrderingPolicy::valid_until`] over the same inputs [`rank`] hands the
/// policy. `None`: the ranking does not depend on the clock.
pub fn valid_until(set: &ReadySet, policy: &dyn OrderingPolicy, now: u64) -> Option<u64> {
    policy.valid_until(&SelectionInputs {
        candidates: candidates(set),
        now,
    })
}

impl Selection {
    /// Counts by stable reason category.
    pub fn exclusion_counts(&self) -> BTreeMap<&'static str, usize> {
        let mut counts = BTreeMap::new();
        for (_, why) in &self.excluded {
            *counts.entry(why.category()).or_insert(0) += 1;
        }
        counts
    }

    fn plain_policy(&self) -> String {
        format!(
            "policy: {} (weighs {})",
            self.policy,
            self.weighs.join(", ")
        )
    }

    fn plain_ranking(&self) -> String {
        let mut out = String::new();
        for (rank, (ranked, item)) in self.ranked.iter().enumerate() {
            out.push_str(&format!("{:>2}. {}\n", rank + 1, item.line()));
            out.push_str(&format!(
                "    {} — {}\n",
                ranked.score,
                ranked.because.join("; ")
            ));
        }
        out.push_str(&format!(
            "\n{}\nready: {}",
            self.plain_policy(),
            self.ready_count
        ));
        out
    }

    /// The compact human face, with optional reason counts.
    pub fn plain_compact(&self, counts: Option<&BTreeMap<&str, usize>>) -> String {
        let mut out = if self.ranked.is_empty() {
            let why = match self.excluded.len() {
                0 => "the ledger has no open items matching the filter".to_string(),
                1 => "1 open item excluded".to_string(),
                n => format!("{n} open items excluded"),
            };
            format!("nothing is ready ({why})\n{}\n", self.plain_policy())
        } else {
            format!("{}\n", self.plain_ranking())
        };
        if let Some(counts) = counts.filter(|counts| !counts.is_empty()) {
            out.push_str("excluded by reason:\n");
            for (reason, count) in counts {
                out.push_str(&format!("  {reason}: {count}\n"));
            }
        }
        out
    }

    /// The human face: the answer first, then what it beat, then what was not offered.
    pub fn plain(&self) -> String {
        if self.ranked.is_empty()
            && self
                .excluded
                .iter()
                .any(|(_, why)| matches!(why, Excluded::ReadyCondition { .. }))
        {
            let n = self.excluded.len();
            let noun = if n == 1 { "item" } else { "items" };
            let mut out = format!(
                "nothing is ready ({n} open {noun} excluded)\npolicy: {}\n",
                self.policy
            );
            for (item, why) in &self.excluded {
                out.push_str(&format!(
                    "  not {}: {}\n",
                    item.short(),
                    why.reason_in(&self.ledger)
                ));
            }
            return out;
        }
        if self.ranked.is_empty() {
            return format!(
                "nothing is ready ({} open {} excluded: {})\npolicy: {}\n",
                self.excluded.len(),
                if self.excluded.len() == 1 {
                    "item"
                } else {
                    "items"
                },
                if self.excluded.is_empty() {
                    "the ledger has no open items matching the filter".to_string()
                } else {
                    self.excluded
                        .iter()
                        .map(|(item, why)| {
                            format!("{} {}", item.short(), why.reason_in(&self.ledger))
                        })
                        .collect::<Vec<_>>()
                        .join("; ")
                },
                self.policy
            );
        }
        let mut out = self.plain_ranking();
        out.push_str(&format!("   excluded: {}\n", self.excluded.len()));
        for (item, why) in &self.excluded {
            out.push_str(&format!(
                "  not {}: {}\n",
                item.short(),
                why.reason_in(&self.ledger)
            ));
        }
        out
    }

    /// The graph face: the reasoning, skolemized, so "why this one" is queryable and not
    /// just printable.
    ///
    /// ★ **The selection's IRI is its moment AND a digest of what it says.** It used to be
    /// the ledger and the millisecond alone, so two different selections in one
    /// millisecond — two policies, two filters — were one subject, and the union idiom
    /// (`urn:rdf:union`) merged two rankings into a selection claiming two policies. The
    /// digest is over the graph this method would write under a placeholder subject, so
    /// two selections share an IRI exactly when they say the same thing — content-addressed,
    /// which also keeps the face deterministic for the cache.
    pub fn turtle(&self) -> Result<Vec<u8>> {
        let placeholder = format!("{}_", self.ledger.selection(self.generated_at));
        let digest = Sha256::digest(model::turtle(&self.graph(&placeholder, None)?)?);
        let selection = format!(
            "{}-{}",
            self.ledger.selection(self.generated_at),
            digest[..8]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        model::turtle(&self.graph(&selection, None)?)
    }

    /// A compact, skolemized graph, with optional reason counts.
    pub fn turtle_compact(&self, counts: Option<&BTreeMap<&str, usize>>) -> Result<Vec<u8>> {
        let placeholder = format!("{}_", self.ledger.selection(self.generated_at));
        let digest = Sha256::digest(model::turtle(&self.graph(&placeholder, Some(counts))?)?);
        let selection = format!(
            "{}-{}",
            self.ledger.selection(self.generated_at),
            digest[..8]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        model::turtle(&self.graph(&selection, Some(counts))?)
    }

    /// The selection as a graph under one subject IRI.
    fn graph(
        &self,
        selection: &str,
        compact: Option<Option<&BTreeMap<&str, usize>>>,
    ) -> Result<Graph> {
        let subject = NamedNode::new(selection)
            .map_err(|e| Error::Endpoint(format!("selection IRI: {e}")))?;
        let mut graph = Graph::new();
        let push = |graph: &mut Graph, s: &NamedNode, p: &str, o: oxrdf::Term| {
            if let Ok(predicate) = NamedNode::new(p) {
                graph.insert(&Triple::new(s.clone(), predicate, o));
            }
        };
        push(
            &mut graph,
            &subject,
            v::ext::TYPE,
            model::named(v::SELECTION_CLASS),
        );
        push(
            &mut graph,
            &subject,
            v::ext::GENERATED_AT,
            model::typed(&sparql::iso8601(self.generated_at), v::ext::XSD_DATETIME),
        );
        push(
            &mut graph,
            &subject,
            v::POLICY,
            model::named(&format!("{}{}", v::iri::POLICY, self.policy)),
        );
        push(
            &mut graph,
            &subject,
            v::READY_COUNT,
            model::typed(&self.ready_count.to_string(), v::ext::XSD_INTEGER),
        );
        if compact.is_none() {
            push(
                &mut graph,
                &subject,
                v::EXCLUDED_COUNT,
                model::typed(&self.excluded.len().to_string(), v::ext::XSD_INTEGER),
            );
        }

        for (position, (ranked, item)) in self.ranked.iter().enumerate() {
            let node = NamedNode::new(format!("{selection}:rank:{}", position + 1))
                .map_err(|e| Error::Endpoint(format!("ranking IRI: {e}")))?;
            push(&mut graph, &subject, v::RANKING, node.clone().into());
            push(
                &mut graph,
                &node,
                v::ext::TYPE,
                model::named(v::RANKING_CLASS),
            );
            push(
                &mut graph,
                &node,
                v::RANK,
                model::typed(&(position + 1).to_string(), v::ext::XSD_INTEGER),
            );
            push(&mut graph, &node, v::ITEM, model::named(&item.iri));
            push(&mut graph, &node, v::SCORE, model::plain(&ranked.score));
            for reason in &ranked.because {
                push(&mut graph, &node, v::BECAUSE, model::plain(reason));
            }
            // The item itself, so the graph answers "what is it" without a second read.
            item.triples(&mut graph);
        }

        if let Some(Some(counts)) = compact {
            for (reason, count) in counts {
                let node = NamedNode::new(format!("{selection}:exclusion-count:reason:{reason}"))
                    .map_err(|e| Error::Endpoint(format!("exclusion count IRI: {e}")))?;
                push(
                    &mut graph,
                    &subject,
                    v::EXCLUSION_COUNT,
                    node.clone().into(),
                );
                push(
                    &mut graph,
                    &node,
                    v::ext::TYPE,
                    model::named(v::EXCLUSION_COUNT_CLASS),
                );
                push(&mut graph, &node, v::REASON, model::plain(reason));
                push(
                    &mut graph,
                    &node,
                    v::EXCLUSION_SIZE,
                    model::typed(&count.to_string(), v::ext::XSD_INTEGER),
                );
            }
        }
        for (position, (item, why)) in self
            .excluded
            .iter()
            .enumerate()
            .filter(|_| compact.is_none())
        {
            let node = NamedNode::new(format!("{selection}:excluded:{}", position + 1))
                .map_err(|e| Error::Endpoint(format!("exclusion IRI: {e}")))?;
            push(&mut graph, &subject, v::EXCLUDED, node.clone().into());
            push(
                &mut graph,
                &node,
                v::ext::TYPE,
                model::named(v::EXCLUSION_CLASS),
            );
            push(&mut graph, &node, v::ITEM, model::named(&item.iri));
            push(
                &mut graph,
                &node,
                v::REASON,
                model::plain(&why.reason_in(&self.ledger)),
            );
        }
        Ok(graph)
    }
}

/// The `blocks` graph over integer indices, so a walk is array work: `name[i]` is a node,
/// `next[i]` its targets in the order the map gives them. The map's keys come first, in
/// sorted order, then any target that is not a key (a node with no edges of its own).
struct Indexed<'a> {
    name: Vec<&'a str>,
    next: Vec<Vec<usize>>,
    keys: usize,
}

fn indexed<'a>(edges: &BTreeMap<&'a str, Vec<&'a str>>) -> Indexed<'a> {
    let mut at: BTreeMap<&'a str, usize> = BTreeMap::new();
    let mut name: Vec<&'a str> = Vec::with_capacity(edges.len());
    for key in edges.keys() {
        at.insert(key, name.len());
        name.push(key);
    }
    let keys = name.len();
    let mut next: Vec<Vec<usize>> = Vec::with_capacity(keys);
    for targets in edges.values() {
        let mut out = Vec::with_capacity(targets.len());
        for target in targets {
            let i = *at.entry(target).or_insert_with(|| {
                name.push(target);
                name.len() - 1
            });
            out.push(i);
        }
        next.push(out);
    }
    next.resize(name.len(), Vec::new());
    Indexed { name, next, keys }
}

/// The `blocks` subgraph's first cycle, as the path that closes it, or `None` when it is
/// a DAG.
///
/// ⚠ Walked by hand rather than asked of SPARQL, and the ecosystem has met this shape
/// before: the process-vocabulary shapes record that a cycle through a name hop is
/// invisible to property paths. `?a ledger:blocks+ ?a` would answer *whether* there is a
/// cycle over a direct predicate but never *which* — and a refusal that cannot name the
/// cycle leaves the operator exactly where the silent empty answer did.
///
/// ★ **An explicit stack, never recursion** (ledger #1422). The graph is anyone's with a
/// ledger's write grant, so its depth is request input: until 0.11.1 this recursed once per
/// link, and a chain about 15,000 long overflowed a 2 MiB stack, the size of a tokio
/// worker's, aborting the whole host on every `next`. The walk is the same depth-first one
/// in the same order, so the cycle reported for a given graph is the one it always was.
fn find_cycle(edges: &BTreeMap<&str, Vec<&str>>) -> Option<Vec<String>> {
    const NEW: u8 = 0;
    const OPEN: u8 = 1;
    const DONE: u8 = 2;
    let graph = indexed(edges);
    let mut mark = vec![NEW; graph.name.len()];
    // The path from the root, each node with the index of its next target to try.
    let mut path: Vec<(usize, usize)> = Vec::new();
    // Sorted iteration: the cycle reported for a given graph is always the same one.
    for root in 0..graph.keys {
        if mark[root] != NEW {
            continue;
        }
        mark[root] = OPEN;
        path.push((root, 0));
        while let Some(top) = path.last_mut() {
            let (node, tried) = *top;
            let Some(&next) = graph.next[node].get(tried) else {
                mark[node] = DONE;
                path.pop();
                continue;
            };
            top.1 += 1;
            match mark[next] {
                DONE => {}
                OPEN => {
                    // The cycle is the suffix of the path from this node, closed by it.
                    let at = path.iter().position(|(n, _)| *n == next)?;
                    let mut cycle: Vec<String> = path[at..]
                        .iter()
                        .map(|(n, _)| graph.name[*n].to_string())
                        .collect();
                    cycle.push(graph.name[next].to_string());
                    return Some(cycle);
                }
                _ => {
                    mark[next] = OPEN;
                    path.push((next, 0));
                }
            }
        }
    }
    None
}

/// For every node of a DAG, how many distinct nodes it blocks, transitively (not counting
/// itself): the leverage `next` ranks by, computed once for the whole graph.
///
/// Children are counted before their parents (a depth-first postorder, with an explicit
/// stack), and then:
///
/// - a node with ONE target counts that target and the target's own count. Exact, because
///   in a DAG a node is never downstream of itself, so nothing is counted twice. This is the
///   chain, linear however long.
/// - a node with SEVERAL targets walks its downstream once, counting each node once. Adding
///   its targets' counts instead would count a diamond's far corner twice
///   (`a_diamond_counts_each_item_once`).
///
/// ⚠ So it is linear on chains and trees of single links, and quadratic only where many
/// nodes each block several items with a large shared downstream. Exact distinct counts in a
/// general DAG cost a reachability computation; the walk here is array work over integer
/// indices, which keeps that case cheap where it does arise.
///
/// ⚠ Only for a DAG: called after [`find_cycle`] found none. On a graph with a cycle it still
/// terminates, but its counts mean nothing.
fn downstream_counts<'a>(edges: &BTreeMap<&'a str, Vec<&'a str>>) -> BTreeMap<&'a str, usize> {
    let graph = indexed(edges);
    let n = graph.name.len();
    // Distinct targets per node: a repeated link is one link.
    let next: Vec<Vec<usize>> = graph
        .next
        .iter()
        .map(|targets| {
            let mut unique = targets.clone();
            unique.sort_unstable();
            unique.dedup();
            unique
        })
        .collect();

    // A postorder of every node: each after everything it reaches.
    let mut order: Vec<usize> = Vec::with_capacity(n);
    let mut visited = vec![false; n];
    let mut path: Vec<(usize, usize)> = Vec::new();
    for root in 0..n {
        if visited[root] {
            continue;
        }
        visited[root] = true;
        path.push((root, 0));
        while let Some(top) = path.last_mut() {
            let (node, tried) = *top;
            match next[node].get(tried) {
                Some(&target) => {
                    top.1 += 1;
                    if !visited[target] {
                        visited[target] = true;
                        path.push((target, 0));
                    }
                }
                None => {
                    order.push(node);
                    path.pop();
                }
            }
        }
    }

    let mut count = vec![0usize; n];
    // The walk's visited set, by generation: `seen[m] == pass` means seen in this pass.
    let mut seen = vec![0usize; n];
    let mut pass = 0usize;
    let mut queue: Vec<usize> = Vec::new();
    for &node in &order {
        count[node] = match next[node].as_slice() {
            [] => 0,
            [only] => count[*only] + 1,
            targets => {
                pass += 1;
                let mut reached = 0;
                queue.clear();
                queue.extend_from_slice(targets);
                while let Some(m) = queue.pop() {
                    if m == node || seen[m] == pass {
                        continue;
                    }
                    seen[m] = pass;
                    reached += 1;
                    queue.extend_from_slice(&next[m]);
                }
                reached
            }
        };
    }
    graph
        .name
        .iter()
        .zip(count)
        .map(|(name, count)| (*name, count))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges<'a>(pairs: &[(&'a str, &'a str)]) -> BTreeMap<&'a str, Vec<&'a str>> {
        let mut map: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (from, to) in pairs {
            map.entry(from).or_default().push(to);
            map.entry(to).or_default();
        }
        map
    }

    #[test]
    fn a_dag_has_no_cycle() {
        assert!(find_cycle(&edges(&[("a", "b"), ("b", "c"), ("a", "c")])).is_none());
    }

    /// ★ The three-item cycle the brief names: not exotic, and silently fatal to a ready
    /// set that does not look for it.
    #[test]
    fn a_three_item_cycle_is_found_and_named() {
        let cycle = find_cycle(&edges(&[("a", "b"), ("b", "c"), ("c", "a")])).expect("a cycle");
        assert_eq!(cycle.first(), cycle.last());
        assert!(cycle.contains(&"a".to_string()));
        assert!(cycle.contains(&"b".to_string()));
        assert!(cycle.contains(&"c".to_string()));
    }

    #[test]
    fn a_self_block_is_a_cycle() {
        assert!(find_cycle(&edges(&[("a", "a")])).is_some());
    }

    #[test]
    fn leverage_counts_the_whole_downstream_not_just_the_next_hop() {
        let graph = edges(&[("a", "b"), ("b", "c"), ("c", "d")]);
        let counts = downstream_counts(&graph);
        assert_eq!(counts["a"], 3);
        assert_eq!(counts["c"], 1);
        assert_eq!(counts["d"], 0);
        assert_eq!(reachable(&graph, "a"), 3);
    }

    #[test]
    fn a_diamond_counts_each_item_once() {
        let graph = edges(&[("a", "b"), ("a", "c"), ("b", "d"), ("c", "d")]);
        assert_eq!(downstream_counts(&graph)["a"], 3);
        assert_eq!(reachable(&graph, "a"), 3);
    }

    /// How many distinct nodes `from` reaches: 0.11.0's per-item walk, kept as the
    /// reference the whole-graph count must agree with.
    fn reachable(edges: &BTreeMap<&str, Vec<&str>>, from: &str) -> usize {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut queue: Vec<&str> = edges.get(from).cloned().unwrap_or_default();
        while let Some(node) = queue.pop() {
            if node == from || !seen.insert(node) {
                continue;
            }
            queue.extend(edges.get(node).cloned().unwrap_or_default());
        }
        seen.len()
    }

    /// 0.11.0's recursive cycle walk, kept as the reference the iterative one must agree with:
    /// the same cycle, not merely a cycle, since the refusal names it.
    fn find_cycle_recursive(edges: &BTreeMap<&str, Vec<&str>>) -> Option<Vec<String>> {
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            Open,
            Done,
        }
        fn walk<'a>(
            node: &'a str,
            edges: &BTreeMap<&'a str, Vec<&'a str>>,
            marks: &mut BTreeMap<&'a str, Mark>,
            stack: &mut Vec<&'a str>,
        ) -> Option<Vec<String>> {
            match marks.get(node) {
                Some(Mark::Done) => return None,
                Some(Mark::Open) => {
                    let at = stack.iter().position(|n| *n == node)?;
                    let mut cycle: Vec<String> =
                        stack[at..].iter().map(|n| n.to_string()).collect();
                    cycle.push(node.to_string());
                    return Some(cycle);
                }
                None => {}
            }
            marks.insert(node, Mark::Open);
            stack.push(node);
            for next in edges.get(node).into_iter().flatten() {
                if let Some(cycle) = walk(next, edges, marks, stack) {
                    return Some(cycle);
                }
            }
            stack.pop();
            marks.insert(node, Mark::Done);
            None
        }
        let mut marks = BTreeMap::new();
        let mut stack = Vec::new();
        for node in edges.keys() {
            if let Some(cycle) = walk(node, edges, &mut marks, &mut stack) {
                return Some(cycle);
            }
        }
        None
    }

    /// A small deterministic generator, so a failure names a seed that reproduces it.
    struct Lcg(u64);
    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) as usize) % n
        }
    }

    /// `n` named nodes with about `links` random edges. With `dag`, every edge runs from a
    /// lower index to a higher one, so the graph has no cycle.
    fn random_graph(seed: u64, n: usize, links: usize, dag: bool) -> Vec<(String, String)> {
        let mut rng = Lcg(seed);
        let mut pairs = Vec::new();
        for _ in 0..links {
            let (a, b) = (rng.below(n), rng.below(n));
            let (a, b) = if dag { (a.min(b), a.max(b)) } else { (a, b) };
            if dag && a == b {
                continue;
            }
            pairs.push((format!("n{a:03}"), format!("n{b:03}")));
        }
        // Every node is a key, as in `next`, where every open item is one.
        for i in 0..n {
            pairs.push((format!("n{i:03}"), String::new()));
        }
        pairs
    }

    fn graph_of(pairs: &[(String, String)]) -> BTreeMap<&str, Vec<&str>> {
        let mut map: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (from, to) in pairs {
            let targets = map.entry(from.as_str()).or_default();
            if !to.is_empty() {
                targets.push(to.as_str());
            }
        }
        for targets in map.values_mut() {
            targets.sort_unstable();
        }
        map
    }

    /// ★ `next`'s ranking is unchanged (ledger #1422): on random DAGs, dense and sparse, the
    /// whole-graph count is the per-item walk's count for every node.
    #[test]
    fn whole_graph_leverage_matches_the_per_item_walk_on_random_dags() {
        for seed in 0..200 {
            let n = 2 + (seed as usize % 40);
            let links = (seed as usize * 7) % (3 * n);
            let pairs = random_graph(seed, n, links, true);
            let graph = graph_of(&pairs);
            assert!(find_cycle(&graph).is_none(), "seed {seed}");
            let counts = downstream_counts(&graph);
            for node in graph.keys() {
                assert_eq!(
                    counts.get(node).copied().unwrap_or_default(),
                    reachable(&graph, node),
                    "seed {seed}, node {node}"
                );
            }
        }
    }

    /// ★ The refusal names the same cycle it always did: on random graphs with and without
    /// cycles, the iterative walk answers exactly what the recursive one did.
    #[test]
    fn the_iterative_cycle_walk_names_the_recursive_walks_cycle() {
        let mut cyclic = 0;
        for seed in 0..300 {
            let n = 2 + (seed as usize % 30);
            let links = 1 + (seed as usize * 5) % (2 * n);
            let pairs = random_graph(seed, n, links, seed % 3 == 0);
            let graph = graph_of(&pairs);
            let found = find_cycle(&graph);
            cyclic += usize::from(found.is_some());
            assert_eq!(found, find_cycle_recursive(&graph), "seed {seed}");
        }
        assert!(cyclic > 50, "the corpus has cycles to find: {cyclic}");
    }

    /// A chain far deeper than any stack would hold one frame per link: the walk is an
    /// explicit stack, so this runs on the test thread (2 MiB) and answers.
    #[test]
    fn a_deep_chain_is_walked_without_recursion() {
        let names: Vec<String> = (0..200_000).map(|i| format!("n{i:06}")).collect();
        let mut graph: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for pair in names.windows(2) {
            graph.insert(pair[0].as_str(), vec![pair[1].as_str()]);
        }
        graph.insert(names[names.len() - 1].as_str(), Vec::new());
        assert!(find_cycle(&graph).is_none());
        let counts = downstream_counts(&graph);
        assert_eq!(counts[names[0].as_str()], names.len() - 1);
        // Closed into a ring, it is one cycle, named from the first node.
        graph.insert(names[names.len() - 1].as_str(), vec![names[0].as_str()]);
        let cycle = find_cycle(&graph).expect("a ring");
        assert_eq!(cycle.len(), names.len() + 1);
        assert_eq!(cycle.first(), cycle.last());
    }
}
