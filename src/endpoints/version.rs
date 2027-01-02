//! An item's earlier versions (ledger #5754): the title and body as they were just before an
//! edit replaced them.
//!
//! ```text
//! urn:iki:ledger:{ledger}:item:{id}:version          Source Delete  the list, no text; erase all
//! urn:iki:ledger:{ledger}:item:{id}:version:id:{v}   Source Exists Delete  one version
//! ```
//!
//! ★ **The text is kept by the edit's own update, never read first and written second.** The
//! item Sink puts [`keep`] in its batch after the edit event and before the replacement, so its
//! `WHERE` reads the title and body that the replacement is about to delete, under the same
//! write lock. It writes only when the edit changes the title or the body, by the same
//! patterns that decide the event's `ledger:editField`.
//!
//! ★ **A node of its own, never fields on the event, and never `ledger:body` or
//! `dcterms:title`.** The history reads every `?p ?o` of each event, and the text index and the
//! title and body searches read those two predicates. A `ledger:EarlierText` holds its text in
//! `ledger:earlierTitle` and `ledger:earlierBody`, which nothing else reads. Its `ledger:onItem`
//! is the item, so a delete archives it and a purge destroys it, as for a comment.
//!
//! `{v}` is the `ledger:itemRevision` of the edit event named by `ledger:replacedBy`: allocated
//! by the store, never reused, and unmoved by an erasure.

use super::*;

use std::collections::BTreeMap;

use serde::Serialize;

const VERSION_FACES: [&str; 2] = [PLAIN, JSON];

/// The most versions one list names. The list is cut past it and says so.
pub(super) const LIST_BOUND: usize = 1000;

/// The node that keeps what `event` replaced: `{event}:text`.
fn node_of(event: &str) -> String {
    format!("{event}:text")
}

/// The update, for the item Sink's batch, that keeps `item`'s title and body as they are when
/// the edit `event` is about to set them to `title` and `body` (SPARQL literals), when it
/// changes either. `held` is the Sink's own guard on the item.
pub(super) fn keep(
    client: &StoreClient<'_, '_>,
    item: &str,
    event: &str,
    held: &str,
    title: &str,
    body: &str,
) -> String {
    let node = node_of(event);
    let title_changes = edited_field(item, "title", v::ext::TITLE, title).changes;
    let body_changes = edited_field(item, "body", v::BODY, body).changes;
    format!(
        "INSERT {{ {} }} WHERE {{ {} }}",
        client.in_graph(&format!(
            "<{node}> <{type_}> <{class}> ; <{on}> <{item}> ; <{by}> <{event}> . \
             <{node}> <{et}> ?earlierTitle . <{node}> <{eb}> ?earlierBody .",
            type_ = v::ext::TYPE,
            class = v::EARLIER_TEXT_CLASS,
            on = v::ON_ITEM,
            by = v::REPLACED_BY,
            et = v::EARLIER_TITLE,
            eb = v::EARLIER_BODY,
        )),
        client.in_graph(&format!(
            "{live} {held} <{event}> <{type_}> <{edit}> . \
             {{ {title_changes} }} UNION {{ {body_changes} }} \
             OPTIONAL {{ <{item}> <{title_p}> ?earlierTitle }} \
             OPTIONAL {{ <{item}> <{body_p}> ?earlierBody }}",
            live = live(item),
            type_ = v::ext::TYPE,
            edit = v::EDIT_EVENT_CLASS,
            title_p = v::ext::TITLE,
            body_p = v::BODY,
        ))
    )
}

/// One earlier version as the list reads it: no text, only its size.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct VersionEntry {
    /// `urn:iki:ledger:{ledger}:item:{id}:version:id:{v}`.
    pub name: String,
    /// The `ledger:itemRevision` of the edit that replaced it.
    pub id: u64,
    /// When the edit that replaced it was made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced_at: Option<String>,
    /// Who made that edit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
    /// The fields that edit changed: `title`, `body` or both.
    pub fields: Vec<String>,
    /// The characters of the title and body kept; 0 once erased.
    pub size: u64,
    pub erased: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub erased_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub erased_by: Option<String>,
    /// The name of the next version, or the item's own IRI when this is the latest.
    pub followed_by: String,
}

#[derive(Serialize)]
struct ListDocument {
    schema: u32,
    ledger: String,
    item: json::ItemRef,
    versions: Vec<VersionEntry>,
    /// How many versions the item has, listed or not.
    total: usize,
    /// Whether the list was cut at [`LIST_BOUND`].
    cut: bool,
    /// Edits of the title or body made before this release, which kept no text.
    edits_before_upgrade: u64,
}

#[derive(Serialize)]
struct VersionDocument {
    schema: u32,
    ledger: String,
    item: json::ItemRef,
    #[serde(flatten)]
    version: VersionEntry,
    title: String,
    body: String,
}

fn version_name(item: &str, id: u64) -> String {
    format!("{item}:version:id:{id}")
}

/// Every earlier version of `item`, in commit order, without its text.
pub(super) async fn list(client: &StoreClient<'_, '_>, item: &str) -> Result<Vec<VersionEntry>> {
    let rows = client
        .select(&format!(
            "SELECT ?node ?rev ?at ?committer ?field ?erasedAt ?erasedBy ?tl ?bl WHERE {{ {} }}",
            client.in_graph(&format!(
                "?node <{type_}> <{class}> ; <{on}> <{item}> ; <{by}> ?event . \
                 ?event <{rev_p}> ?rev . \
                 OPTIONAL {{ ?event <{created}> ?at }} \
                 OPTIONAL {{ ?event <{committer_p}> ?committer }} \
                 OPTIONAL {{ ?event <{field_p}> ?field }} \
                 OPTIONAL {{ ?node <{erased_at}> ?erasedAt }} \
                 OPTIONAL {{ ?node <{erased_by}> ?erasedBy }} \
                 OPTIONAL {{ ?node <{et}> ?t BIND(STRLEN(?t) AS ?tl) }} \
                 OPTIONAL {{ ?node <{eb}> ?b BIND(STRLEN(?b) AS ?bl) }}",
                type_ = v::ext::TYPE,
                class = v::EARLIER_TEXT_CLASS,
                on = v::ON_ITEM,
                by = v::REPLACED_BY,
                rev_p = v::ITEM_REVISION,
                created = v::ext::CREATED,
                committer_p = v::COMMITTER,
                field_p = v::EDIT_FIELD,
                erased_at = v::ERASED_AT,
                erased_by = v::ERASED_BY,
                et = v::EARLIER_TITLE,
                eb = v::EARLIER_BODY,
            ))
        ))
        .await?;
    let mut by_id: BTreeMap<u64, VersionEntry> = BTreeMap::new();
    for row in &rows {
        let Some(id) = row.get("rev").and_then(|r| r.value.parse::<u64>().ok()) else {
            continue;
        };
        let get = |name: &str| row.get(name).map(|b| b.value.clone());
        let size = |name: &str| {
            row.get(name)
                .and_then(|b| b.value.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let entry = by_id.entry(id).or_insert_with(|| VersionEntry {
            name: version_name(item, id),
            id,
            replaced_at: None,
            replaced_by: None,
            fields: Vec::new(),
            size: 0,
            erased: false,
            erased_at: None,
            erased_by: None,
            followed_by: String::new(),
        });
        if let Some(at) = get("at").as_deref().and_then(model::millis) {
            entry.replaced_at = Some(sparql::iso8601(at));
        }
        entry.replaced_by = entry.replaced_by.take().or(get("committer"));
        if let Some(field) = get("field") {
            if (field == "title" || field == "body") && !entry.fields.contains(&field) {
                entry.fields.push(field);
            }
        }
        if let Some(at) = get("erasedAt") {
            entry.erased = true;
            entry.erased_at = model::millis(&at).map(sparql::iso8601).or(Some(at));
        }
        entry.erased_by = entry.erased_by.take().or(get("erasedBy"));
        entry.size = entry.size.max(size("tl") + size("bl"));
    }
    let mut versions: Vec<VersionEntry> = by_id.into_values().collect();
    for entry in &mut versions {
        entry
            .fields
            .sort_by_key(|f| if f == "title" { 0 } else { 1 });
    }
    let names: Vec<String> = versions.iter().map(|e| e.name.clone()).collect();
    for (i, entry) in versions.iter_mut().enumerate() {
        entry.followed_by = names
            .get(i + 1)
            .cloned()
            .unwrap_or_else(|| item.to_string());
    }
    Ok(versions)
}

/// Edits of `item`'s title or body that kept no text: every one made before this release.
async fn edits_before_upgrade(client: &StoreClient<'_, '_>, item: &str) -> Result<u64> {
    let rows = client
        .select(&format!(
            "SELECT (COUNT(DISTINCT ?event) AS ?n) WHERE {{ {} }}",
            client.in_graph(&format!(
                "?event <{on}> <{item}> ; <{type_}> <{edit}> ; <{field_p}> ?field . \
                 FILTER(STR(?field) = \"title\" || STR(?field) = \"body\") \
                 FILTER NOT EXISTS {{ ?kept <{by}> ?event }}",
                on = v::ON_ITEM,
                type_ = v::ext::TYPE,
                edit = v::EDIT_EVENT_CLASS,
                field_p = v::EDIT_FIELD,
                by = v::REPLACED_BY,
            ))
        ))
        .await?;
    Ok(rows
        .first()
        .and_then(|row| row.get("n"))
        .and_then(|n| n.value.parse().ok())
        .unwrap_or(0))
}

/// The kept title and body of version `id`, or `None` when it has none (erased, or absent).
async fn text(
    client: &StoreClient<'_, '_>,
    item: &str,
    id: u64,
) -> Result<Option<(String, String)>> {
    let rows = client
        .select(&format!(
            "SELECT ?t ?b WHERE {{ {} }}",
            client.in_graph(&format!(
                "?node <{type_}> <{class}> ; <{on}> <{item}> ; <{by}> ?event . \
                 ?event <{rev_p}> {id} . ?node <{et}> ?t . OPTIONAL {{ ?node <{eb}> ?b }}",
                type_ = v::ext::TYPE,
                class = v::EARLIER_TEXT_CLASS,
                on = v::ON_ITEM,
                by = v::REPLACED_BY,
                rev_p = v::ITEM_REVISION,
                et = v::EARLIER_TITLE,
                eb = v::EARLIER_BODY,
            ))
        ))
        .await?;
    Ok(rows.first().map(|row| {
        (
            row.get("t").map(|t| t.value.clone()).unwrap_or_default(),
            row.get("b").map(|b| b.value.clone()).unwrap_or_default(),
        )
    }))
}

/// What the item Sink takes back: the title, a blank line, the body.
fn sinkable(title: &str, body: &str) -> String {
    if body.is_empty() {
        format!("{title}\n")
    } else {
        format!("{title}\n\n{body}\n")
    }
}

/// Erase the text of version `id`, or of every version when `None`, under the purge grant.
/// The node stays, with who erased it and when. A version already erased is left as it is.
async fn erase(
    client: &StoreClient<'_, '_>,
    inv: &Invocation<'_>,
    item: &str,
    id: Option<u64>,
) -> Result<()> {
    let now = now_ms(inv)?;
    let who = attribution::Attribution::committer(inv)?;
    let mut mark = format!("?node <{}> {} .", v::ERASED_AT, datetime(now));
    if let Some(committer) = &who.committer {
        mark.push_str(&format!(" ?node <{}> <{committer}> .", v::ERASED_BY));
    }
    let which = match id {
        Some(id) => format!("?event <{}> {id} .", v::ITEM_REVISION),
        None => String::new(),
    };
    client
        .update(&format!(
            "DELETE {{ {} }} INSERT {{ {} }} WHERE {{ {} }}",
            client.in_graph(&format!(
                "?node <{}> ?t . ?node <{}> ?b .",
                v::EARLIER_TITLE,
                v::EARLIER_BODY
            )),
            client.in_graph(&mark),
            client.in_graph(&format!(
                "?node <{type_}> <{class}> ; <{on}> <{item}> ; <{by}> ?event . {which} \
                 FILTER NOT EXISTS {{ ?node <{erased}> ?erasedAny }} \
                 OPTIONAL {{ ?node <{et}> ?t }} OPTIONAL {{ ?node <{eb}> ?b }}",
                type_ = v::ext::TYPE,
                class = v::EARLIER_TEXT_CLASS,
                on = v::ON_ITEM,
                by = v::REPLACED_BY,
                erased = v::ERASED_AT,
                et = v::EARLIER_TITLE,
                eb = v::EARLIER_BODY,
            ))
        ))
        .await?;
    // ★ As a purge does: the text index and the store's compaction of what was deleted.
    text_index::compact(client).await?;
    Ok(())
}

/// One version's id from the IRI's `{v}`.
fn parse_id(inv: &Invocation<'_>) -> Result<u64> {
    let raw = inv.bindings.get("v").unwrap_or("");
    raw.parse::<u64>().map_err(|_| Error::InvalidArgument {
        name: "v".to_string(),
        detail: format!(
            "`{raw}` is not a version id: a version is named by the whole number that the \
             list of versions gives it"
        ),
    })
}

/// `urn:iki:ledger:{ledger}:item:{id}:version`.
#[derive(Clone)]
pub(super) struct VersionsEndpoint;

#[async_trait]
impl Endpoint for VersionsEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        match inv.request.verb {
            Verb::Source => {
                let client = StoreClient::new(inv, ledger_for(inv, Need::Read)?);
                let want = wanted_face(inv, &VERSION_FACES)?;
                let item = require_item(&client, flight::part_id(inv)?).await?;
                let mut versions = list(&client, &item.iri).await?;
                let before = edits_before_upgrade(&client, &item.iri).await?;
                let total = versions.len();
                let cut = total > LIST_BOUND;
                versions.truncate(LIST_BOUND);
                if want == JSON {
                    let ledger = client.ledger();
                    return Ok(json_face(json::render(&ListDocument {
                        schema: json::SCHEMA,
                        ledger: ledger.name().to_string(),
                        item: json::item_ref(ledger, item.number, &item.iri),
                        versions,
                        total,
                        cut,
                        edits_before_upgrade: before,
                    })?));
                }
                let mut text = match total {
                    0 => format!("{} has no earlier versions\n", item.short()),
                    1 => format!("{}: 1 earlier version, oldest first\n", item.short()),
                    n => format!("{}: {n} earlier versions, oldest first\n", item.short()),
                };
                for entry in &versions {
                    text.push_str(&line(entry));
                }
                if cut {
                    text.push_str(&format!(
                        "the list stops at {LIST_BOUND} versions: {} later ones are not listed\n",
                        total - LIST_BOUND
                    ));
                }
                if before > 0 {
                    text.push_str(&format!(
                        "{before} earlier {} of the title or body kept no text: made before \
                         earlier versions were kept\n",
                        if before == 1 { "edit" } else { "edits" }
                    ));
                }
                face(text, None, PLAIN)
            }
            Verb::Delete => {
                let client = StoreClient::new(inv, ledger_for(inv, Need::Purge)?);
                let item = require_item(&client, flight::part_id(inv)?).await?;
                erase(&client, inv, &item.iri, None).await?;
                Ok(plain(format!(
                    "erased the text of every earlier version of {} {}; a mark of each \
                     erasure stays\n",
                    item.short(),
                    item.iri
                )))
            }
            verb => Err(unsupported("ledger-item-versions", verb)),
        }
    }

    fn name(&self) -> &str {
        "ledger-item-versions"
    }

    fn describe(&self) -> Description {
        Description::new("ledger-item-versions")
            .title("An item's earlier versions")
            .summary(
                "The title and body an item had just before each edit that changed them, kept \
                 since this release. The list holds no text: each version's id, when and by \
                 whom it was replaced, which fields changed, its size and whether it was \
                 erased.",
            )
            .verb(Verb::Meta)
            .action(read_action(
                ikigai_core::ActionSpec::new(Verb::Source)
                    .input(ledger_arg("item:{id}:version"))
                    .summary("Every earlier version, oldest first, without its text.")
                    .input(flight::item_id_input())
                    .input(as_arg(&VERSION_FACES))
                    .output(PLAIN)
                    .output(JSON),
            ))
            .action(write_scopes(
                ikigai_core::ActionSpec::new(Verb::Delete)
                    .input(ledger_arg("item:{id}:version"))
                    .summary(
                        "Erase the text of every earlier version. Each keeps who erased it \
                         and when.",
                    )
                    .input(flight::item_id_input())
                    .output(PLAIN),
                CAP_PURGE,
            ))
    }
}

/// A version's line in the list.
fn line(entry: &VersionEntry) -> String {
    let mut out = format!(
        "version {}  replaced at {}",
        entry.id,
        entry.replaced_at.as_deref().unwrap_or("an unknown time")
    );
    if let Some(by) = &entry.replaced_by {
        out.push_str(&format!(" by {by}"));
    }
    if !entry.fields.is_empty() {
        out.push_str(&format!("  changed {}", entry.fields.join(" and ")));
    }
    if entry.erased {
        out.push_str(&format!(
            "  erased at {}",
            entry.erased_at.as_deref().unwrap_or("an unknown time")
        ));
        if let Some(by) = &entry.erased_by {
            out.push_str(&format!(" by {by}"));
        }
    } else {
        out.push_str(&format!(
            "  {} {}",
            entry.size,
            if entry.size == 1 {
                "character"
            } else {
                "characters"
            }
        ));
    }
    out.push('\n');
    out
}

/// `urn:iki:ledger:{ledger}:item:{id}:version:id:{v}`.
#[derive(Clone)]
pub(super) struct VersionEndpoint;

#[async_trait]
impl Endpoint for VersionEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let need = if inv.request.verb == Verb::Delete {
            Need::Purge
        } else {
            Need::Read
        };
        let client = StoreClient::new(inv, ledger_for(inv, need)?);
        let item = require_item(&client, flight::part_id(inv)?).await?;
        let id = parse_id(inv)?;
        let versions = list(&client, &item.iri).await?;
        let found = versions.into_iter().find(|entry| entry.id == id);
        let missing = || {
            Error::NotFound(format!(
                "{} has no earlier version {id}: the list of versions names the ones it has",
                item.short()
            ))
        };
        match inv.request.verb {
            Verb::Exists => face(
                if found.is_some() { "true\n" } else { "false\n" }.to_string(),
                None,
                PLAIN,
            ),
            Verb::Delete => {
                let entry = found.ok_or_else(missing)?;
                erase(&client, inv, &item.iri, Some(id)).await?;
                Ok(plain(format!(
                    "erased the text of version {id} of {} {}; a mark of the erasure stays\n",
                    item.short(),
                    entry.name
                )))
            }
            Verb::Source => {
                let want = wanted_face(inv, &VERSION_FACES)?;
                let entry = found.ok_or_else(missing)?;
                let erased = || {
                    Error::NotFound(format!(
                        "version {id} of {} was erased at {}{}: its text is gone, and only \
                         the mark of the erasure stays",
                        item.short(),
                        entry.erased_at.as_deref().unwrap_or("an unknown time"),
                        entry
                            .erased_by
                            .as_deref()
                            .map(|by| format!(" by {by}"))
                            .unwrap_or_default()
                    ))
                };
                if entry.erased {
                    return Err(erased());
                }
                let Some((title, body)) = text(&client, &item.iri, id).await? else {
                    return Err(erased());
                };
                if want == JSON {
                    let ledger = client.ledger();
                    return Ok(json_face(json::render(&VersionDocument {
                        schema: json::SCHEMA,
                        ledger: ledger.name().to_string(),
                        item: json::item_ref(ledger, item.number, &item.iri),
                        version: entry,
                        title,
                        body,
                    })?));
                }
                face(sinkable(&title, &body), None, PLAIN)
            }
            verb => Err(unsupported("ledger-item-version", verb)),
        }
    }

    fn name(&self) -> &str {
        "ledger-item-version"
    }

    fn describe(&self) -> Description {
        Description::new("ledger-item-version")
            .title("One earlier version of an item")
            .summary(
                "The title and body as they were just before one edit. Its text is what the \
                 item Sink takes, so sinking it into the item puts it back as an ordinary edit.",
            )
            .verb(Verb::Meta)
            .action(read_action(
                ikigai_core::ActionSpec::new(Verb::Source)
                    .input(ledger_arg("item:{id}:version:id:{v}"))
                    .summary(
                        "The title, a blank line and the body in text; in JSON, with the id, \
                         when and by whom it was replaced, the fields changed, and \
                         `followed_by`, the next version's name or the item's.",
                    )
                    .input(flight::item_id_input())
                    .input(as_arg(&VERSION_FACES))
                    .output(PLAIN)
                    .output(JSON),
            ))
            .action(read_action(
                ikigai_core::ActionSpec::new(Verb::Exists)
                    .input(ledger_arg("item:{id}:version:id:{v}"))
                    .summary("Whether the version exists, erased or not.")
                    .input(flight::item_id_input())
                    .output(PLAIN),
            ))
            .action(write_scopes(
                ikigai_core::ActionSpec::new(Verb::Delete)
                    .input(ledger_arg("item:{id}:version:id:{v}"))
                    .summary("Erase this version's text. Who erased it and when stay.")
                    .input(flight::item_id_input())
                    .output(PLAIN),
                CAP_PURGE,
            ))
    }
}
