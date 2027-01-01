//! An item's history (ledger #2841): `urn:iki:ledger:{ledger}:item:{id}:history`, every event
//! on one item, oldest first, under the item's read grant.
//!
//! The events are the ones the item's updates wrote: claims, releases, closes and reopens, and
//! edits with what they changed, and any an importer recorded afterward (ledger #2843), which
//! every face says are imported. This reads them and decides nothing.
//!
//! ⚠ **A ledger stays a boundary.** An event on a cross-ledger link names the other item by its
//! IRI, which the link itself shows this ledger's readers, and this face looks up nothing of it,
//! neither its title nor whether it still exists. The target's own history has no event for a
//! link it only mirrors. A close's evidence is the same (ledger #2842): its IRIs, as the close
//! stored them.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

use crate::lifecycle;
use crate::sparql::iso8601;

const HISTORY_FACES: [&str; 2] = [PLAIN, JSON];

/// One event node as the store holds it: its class and, per predicate, its values.
#[derive(Default)]
struct Node {
    class: String,
    values: BTreeMap<String, BTreeSet<String>>,
}

impl Node {
    fn all(&self, predicate: &str) -> Vec<String> {
        self.values
            .get(predicate)
            .map(|held| held.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn one(&self, predicate: &str) -> Option<String> {
        self.values.get(predicate)?.iter().next().cloned()
    }
}

/// The events of `item`, in ONE query, in commit order (ledger #4199): by `ledger:itemRevision`,
/// after any legacy events without one, which keep the old order, oldest first and events of
/// one millisecond in the order their ids were minted.
pub(super) async fn read(
    client: &StoreClient<'_, '_>,
    item: &str,
) -> Result<Vec<json::HistoryEvent>> {
    read_after(client, item, None).await
}

async fn read_after(
    client: &StoreClient<'_, '_>,
    item: &str,
    after: Option<u64>,
) -> Result<Vec<json::HistoryEvent>> {
    // A delta also carries the epoch the transition feed recorded for a new claim.
    let delta = after
        .map(|r| {
            format!(
                "?event <{}> ?revision . FILTER(?revision > {r}) \
                 OPTIONAL {{ ?entry <{}> ?event ; <{}> ?claimEpoch }}",
                v::ITEM_REVISION,
                v::TRANSITION_EVENT,
                v::TRANSITION_EPOCH
            )
        })
        .unwrap_or_default();
    let rows = client
        .select(&format!(
            "SELECT ?event ?class ?p ?o ?claimEpoch WHERE {{ {} }}",
            client.in_graph(&format!(
                "?event <{on}> <{item}> ; <{type_}> ?class ; ?p ?o . \
                 {delta} FILTER(?class IN (<{claim}>, <{release}>, <{status}>, <{edit}>, <{lapse}>))",
                on = v::ON_ITEM,
                type_ = v::ext::TYPE,
                claim = v::CLAIM_EVENT_CLASS,
                release = v::RELEASE_EVENT_CLASS,
                status = v::STATUS_EVENT_CLASS,
                edit = v::EDIT_EVENT_CLASS,
                lapse = v::LAPSE_EVENT_CLASS,
            ))
        ))
        .await?;
    let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
    for row in &rows {
        let (Some(event), Some(class), Some(p), Some(o)) = (
            row.get("event"),
            row.get("class"),
            row.get("p"),
            row.get("o"),
        ) else {
            continue;
        };
        let node = nodes.entry(event.value.clone()).or_default();
        node.class = class.value.clone();
        if let Some(epoch) = row.get("claimEpoch") {
            node.values
                .entry(v::TRANSITION_EPOCH.to_string())
                .or_default()
                .insert(epoch.value.clone());
        }
        node.values
            .entry(p.value.clone())
            .or_default()
            .insert(o.value.clone());
    }
    // ★ Commit order (ledger #4199): an event with no revision (written before ledger #4199, or
    // recorded afterward by an importer as history only) first, in the legacy order, time then
    // id, which is approximate; then every event with one, by revision.
    let mut events: Vec<((bool, u64, u64, String), json::HistoryEvent)> = nodes
        .into_iter()
        .map(|(iri, node)| {
            let at = node
                .one(v::ext::CREATED)
                .and_then(|when| model::millis(&when));
            let revision = node
                .one(v::ITEM_REVISION)
                .and_then(|revision| revision.parse::<u64>().ok());
            let id = iri.rsplit(':').next().unwrap_or(&iri).to_string();
            let key = (
                revision.is_some(),
                revision.unwrap_or(0),
                at.unwrap_or(0),
                id,
            );
            (key, event(iri, &node, at, revision))
        })
        .collect();
    events.sort_by(|a, b| a.0.cmp(&b.0));
    // A malformed revision (for example a decimal written outside the ledger) can
    // pass SPARQL's numeric comparison but cannot supply an integer cursor.
    Ok(events
        .into_iter()
        .map(|(_, event)| event)
        .filter(|event| after.is_none_or(|r| event.item_revision > Some(r)))
        .collect())
}

fn event(iri: String, node: &Node, at: Option<u64>, revision: Option<u64>) -> json::HistoryEvent {
    let kind = if node.class == v::CLAIM_EVENT_CLASS {
        "claim".to_string()
    } else if node.class == v::RELEASE_EVENT_CLASS {
        "release".to_string()
    } else if node.class == v::LAPSE_EVENT_CLASS {
        "lapse".to_string()
    } else if node.class == v::STATUS_EVENT_CLASS {
        if node.one(v::STATUS).as_deref() == Some(v::CLOSED) {
            "closed".to_string()
        } else {
            "reopened".to_string()
        }
    } else {
        node.one(v::EDIT_KIND).unwrap_or_else(|| "edit".to_string())
    };
    // An edit's fields, in the order an item reads rather than the order the store sorts them.
    let mut fields = node.all(v::EDIT_FIELD);
    fields.sort_by_key(|field| match field.as_str() {
        "title" => 0,
        "body" => 1,
        "priority" => 2,
        "revision" => 3,
        _ => 4,
    });
    // History only (ledger #2843) is an event a batch recorded, which alone carries a source
    // id; a claimed date alone is also a link or a state move an importer dated (ledger #2934),
    // which changed its item.
    let imported = node.one(v::EVENT_KEY).is_some();
    // All event kinds follow the same date rule; status events mark their source date
    // with closedAtSource, while other events use createdSource.
    let claimed = node.one(v::CREATED_SOURCE).is_some() || node.one(v::CLOSED_AT_SOURCE).is_some();
    let lifecycle_version = (kind == "state" && !imported).then(|| node.one(v::LIFECYCLE_VERSION));
    json::HistoryEvent {
        iri,
        kind,
        at: at.map(iso8601),
        committer: node.one(v::COMMITTER),
        imported,
        source_id: node.one(v::EVENT_KEY),
        author: node.one(v::AUTHOR),
        committed: claimed
            .then(|| node.one(v::COMMITTED_AT))
            .flatten()
            .and_then(|when| model::millis(&when))
            .map(iso8601),
        label: node.one(v::EDIT_LABEL),
        state_from: node.one(v::STATE_FROM),
        state_to: node.one(v::STATE_TO),
        lifecycle_version,
        link_type: node
            .one(v::EDIT_LINK_TYPE)
            .map(|predicate| across::short(&predicate).to_string()),
        targets: node.all(v::EDIT_TARGET),
        fields,
        holder: node.one(v::CLAIMED_BY),
        claimed_early: (node.one(v::CLAIMED_EARLY).as_deref() == Some("true")).then_some(true),
        reason: node.one(v::RELEASE_REASON).or_else(|| {
            let reason = node.one(v::CLOSED_REASON)?;
            v::close_reason_name(&reason).map(str::to_string)
        }),
        evidence: node.all(v::EVIDENCE),
        caused_by: node.all(v::CAUSED_BY),
        override_reason: node.one(v::OVERRIDE_REASON),
        epoch: node
            .one(if node.class == v::CLAIM_EVENT_CLASS {
                v::TRANSITION_EPOCH
            } else {
                v::LAPSED_EPOCH
            })
            .and_then(|epoch| epoch.parse().ok()),
        lapsed: node
            .one(v::LAPSED_AT)
            .and_then(|when| model::millis(&when))
            .map(iso8601),
        item_revision: revision,
        order: json::order_of(revision),
    }
}

/// What a close names: its verdict and its evidence, with an item on a `duplicate` or
/// `superseded` close named as its target. Empty for a close written before 0.18.0, which holds
/// neither.
fn closed(event: &json::HistoryEvent) -> String {
    let Some(reason) = &event.reason else {
        return String::new();
    };
    let words = evidence::target_words(reason);
    let (targets, rest): (Vec<&String>, Vec<&String>) = event
        .evidence
        .iter()
        .partition(|iri| words.is_some() && Ledger::item_iri(iri).is_some());
    let join = |iris: &[&String]| {
        iris.iter()
            .map(|iri| iri.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut said = match words {
        Some(words) if !targets.is_empty() => format!("{words} {}", join(&targets)),
        _ => reason.clone(),
    };
    if !rest.is_empty() {
        said.push_str(&format!(", evidence {}", join(&rest)));
    }
    if !event.caused_by.is_empty() {
        said.push_str(&format!(", caused by {}", event.caused_by.join(" ")));
    }
    if let Some(reason) = &event.override_reason {
        said.push_str(&format!(", overriding its close condition: {reason}"));
    }
    said
}

/// An event's line: its time, then what happened in words, then who.
fn line(event: &json::HistoryEvent) -> String {
    let mut what = event.kind.clone();
    let targets = event.targets.join(" ");
    let object = match event.kind.as_str() {
        "label" | "unlabel" => event.label.clone(),
        "state" => event
            .state_from
            .as_ref()
            .zip(event.state_to.as_ref())
            .map(|(from, to)| {
                format!(
                    "{} to {}",
                    lifecycle::state_name(from),
                    lifecycle::state_name(to)
                )
            }),
        "link" | "unlink" => event
            .link_type
            .as_ref()
            .map(|link_type| format!("{link_type} {targets}")),
        "about" | "unabout" => (!targets.is_empty()).then_some(targets),
        "edit" => (!event.fields.is_empty()).then(|| event.fields.join(", ")),
        "claim" => event.holder.as_ref().map(|holder| {
            if event.claimed_early == Some(true) {
                format!("{holder} (started early, bypassing the ready condition)")
            } else {
                holder.clone()
            }
        }),
        "release" => event.holder.as_ref().map(|holder| match &event.reason {
            Some(reason) => format!("{holder} ({reason})"),
            None => holder.clone(),
        }),
        "closed" | "close" => Some(closed(event)),
        // `lapse worker-1 at epoch 2, whose lease ran out at …`
        "lapse" => event.holder.as_ref().map(|holder| {
            let mut said = holder.clone();
            if let Some(epoch) = event.epoch {
                said.push_str(&format!(" at epoch {epoch}"));
            }
            if let Some(lapsed) = &event.lapsed {
                said.push_str(&format!(", whose lease ran out at {lapsed}"));
            }
            said
        }),
        // A defer, a resume and a reopen have nothing more to name.
        _ => Some(String::new()),
    };
    match object {
        Some(object) if object.is_empty() => {}
        Some(object) => what.push_str(&format!(" {object}")),
        None => what.push_str(" (no object recorded: nothing changed, or written before 0.18.0)"),
    }
    match &event.lifecycle_version {
        Some(Some(version)) => what.push_str(&format!("  lifecycle version {version}")),
        Some(None) => what.push_str("  no lifecycle version recorded (written before 0.18.0)"),
        None => {}
    }
    match (&event.author, &event.committer) {
        (Some(author), Some(committer)) => what.push_str(&format!(
            "  by {author} (claimed by an importer)  committer {committer}"
        )),
        (_, Some(committer)) => what.push_str(&format!("  by {committer}")),
        _ => {}
    }
    let at = event.at.as_deref().unwrap_or("an unknown time");
    if event.imported {
        return format!("{at} (claimed)  imported {what}\n");
    }
    if event.committed.is_some() {
        return format!("{at} (claimed)  {what}\n");
    }
    format!("{at}  {what}\n")
}

/// `urn:iki:ledger:{ledger}:item:{id}:history`.
#[derive(Clone)]
pub(super) struct HistoryEndpoint;

#[async_trait]
impl Endpoint for HistoryEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        if inv.request.verb != Verb::Source {
            return Err(unsupported("ledger-item-history", inv.request.verb));
        }
        let client = StoreClient::new(inv, ledger_for(inv, Need::Read)?);
        let want = wanted_face(inv, &HISTORY_FACES)?;
        let after = revision_after(inv, "after")?;
        let item = require_item(&client, flight::part_id(inv)?).await?;
        let events = read_after(&client, &item.iri, after).await?;
        if want == JSON {
            let ledger = client.ledger();
            return Ok(json_face(json::render(&json::HistoryDocument {
                schema: json::SCHEMA,
                ledger: ledger.name().to_string(),
                item: json::item_ref(ledger, item.number, &item.iri),
                events,
            })?));
        }
        let mut text = match (events.len(), after) {
            (0, None) => format!("{} has no recorded events\n", item.short()),
            (0, Some(r)) => format!("{} has no events after revision {r}\n", item.short()),
            (n, _) => format!("{}: {n} event(s)\n", item.short()),
        };
        for event in &events {
            text.push_str(&line(event));
        }
        face(text, None, PLAIN)
    }

    fn name(&self) -> &str {
        "ledger-item-history"
    }

    fn describe(&self) -> Description {
        Description::new("ledger-item-history")
            .title("An item's history")
            .summary(
                "Every event on one item, oldest first: its claims, releases, closes with their \
                 verdict and evidence, reopens, and its edits with what each changed (the label, \
                 the states before and after, the link and the other item, the about target, the \
                 names of the fields, never their values; a state change also names the version \
                 of the lifecycle it was checked against), and each lapsed lease a sweep \
                 recorded, with its holder and epoch. The other item of a link across \
                 ledgers, and a close's evidence, are named by IRI and nothing else.",
            )
            .verb(Verb::Meta)
            .action(read_action(
                ikigai_core::ActionSpec::new(Verb::Source)
                    .input(ledger_arg("item:{id}:history"))
                    .summary(
                        "One line per event in text, under a count; in JSON, the events with the \
                         states as IRIs.",
                    )
                    .input(flight::item_id_input())
                    .input(revision_arg("after", "events"))
                    .input(as_arg(&HISTORY_FACES))
                    .output(PLAIN)
                    .output(JSON),
            ))
    }
}
