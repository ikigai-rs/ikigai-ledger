//! **A deferred item's revisit date and its revisit signals** (ledger #4935, the second part of
//! `docs/design/deferred-revisit.md`).
//!
//! ```text
//! urn:iki:ledger:{ledger}:item:{id}:revisit   Source  read:   deferred or not, and its date or `no date`
//!                                             Sink    write:  replace the date (revisit_by=)
//!                                             Delete  write:  remove the date
//! ```
//!
//! The revisit condition is the condition resource's, with `when=revisit`
//! (`endpoints/condition.rs`). Both are inputs to a read, never a transition: nothing here
//! resumes an item, and `next` reads neither. A date or a condition on an item that is not
//! deferred is ignored by every read.

use super::*;

use super::condition::{Checking, Signal};

/// What an item's `ledger:revisitBy` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Date {
    /// No date.
    None,
    /// Exactly one valid calendar date.
    One(String),
    /// A value that is not exactly one valid date: the reason, a clause after `because`.
    Uncheckable(String),
}

/// Read `item`'s `ledger:revisitBy`, checked as `deferred=due` checks it: one value, typed
/// `xsd:date`, a real calendar date.
pub(super) async fn read_date(client: &StoreClient<'_, '_>, item: &str) -> Result<Date> {
    let rows = client
        .select(&format!(
            "SELECT ?date WHERE {{ {} }} ORDER BY STR(?date)",
            client.in_graph(&format!("<{item}> <{}> ?date", v::REVISIT_BY))
        ))
        .await?;
    let values: Vec<&sparql::Binding> = rows.iter().filter_map(|row| row.get("date")).collect();
    Ok(match values.as_slice() {
        [] => Date::None,
        [one] => {
            let valid = one.datatype.as_deref() == Some(v::ext::XSD_DATE)
                && parse_date_named("revisit_by", "", &one.value).as_deref()
                    == Ok(one.value.as_str());
            if valid {
                Date::One(one.value.clone())
            } else {
                Date::Uncheckable(format!(
                    "it holds {}, which is not a calendar date",
                    one.value
                ))
            }
        }
        several => {
            let words: Vec<&str> = several.iter().map(|b| b.value.as_str()).collect();
            Date::Uncheckable(format!(
                "it holds {} dates, {}, and it may hold one",
                several.len(),
                crate::condition::in_words(&words)
            ))
        }
    })
}

/// The open deferred items that carry a revisit condition, each with its signal: what
/// `deferred=triggered` (met) and `deferred=uncheckable` (cannot be checked) select. Each is
/// read from this ledger's graph alone, so the listing stays cached on that graph's thread.
pub(super) async fn signals(
    client: &StoreClient<'_, '_>,
    kinds: &Checking,
) -> Result<Vec<(String, Signal)>> {
    let rows = client
        .select(&format!(
            "SELECT DISTINCT ?item WHERE {{ {} }} ORDER BY ?item",
            client.in_graph(&format!(
                "?item <{}> true ; <{}> ?condition ; <{}> <{}>",
                v::DEFERRED,
                v::REVISIT_WHEN,
                v::STATUS,
                v::OPEN
            ))
        ))
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let Some(item) = row.get("item") else {
            continue;
        };
        if let Some((_, signal)) = condition::revisit_signal(client, &item.value, kinds).await? {
            out.push((item.value.clone(), signal));
        }
    }
    Ok(out)
}

/// The item detail's revisit lines (ledger #4935), only for a deferred item that carries a
/// date or a revisit condition, so every other item's detail is byte for byte what it was.
pub(super) async fn detail_lines(
    client: &StoreClient<'_, '_>,
    item: &Item,
    kinds: &Checking,
) -> Result<String> {
    if !item.deferred {
        return Ok(String::new());
    }
    let mut text = String::new();
    match read_date(client, &item.iri).await? {
        Date::None => {}
        Date::One(date) => text.push_str(&format!("revisit by: {date}\n")),
        Date::Uncheckable(why) => {
            text.push_str(&format!("revisit by: cannot be checked, because {why}\n"))
        }
    }
    if let Some((_, signal)) = condition::revisit_signal(client, &item.iri, kinds).await? {
        text.push_str(&condition::revisit_detail_line(
            client.ledger(),
            item,
            &signal,
        ));
    }
    Ok(text)
}

/// The item's JSON detail's `revisit` (ledger #4935): `None` unless the item is deferred and
/// carries a date or a condition.
pub(super) async fn detail_json(
    client: &StoreClient<'_, '_>,
    item: &Item,
    kinds: &Checking,
) -> Result<(Option<json::RevisitDate>, Option<json::ConditionState>)> {
    if !item.deferred {
        return Ok((None, None));
    }
    let date = match read_date(client, &item.iri).await? {
        Date::None => None,
        Date::One(date) => Some(json::RevisitDate {
            by: Some(date),
            unchecked: None,
        }),
        Date::Uncheckable(why) => Some(json::RevisitDate {
            by: None,
            unchecked: Some(format!("cannot be checked, because {why}")),
        }),
    };
    let condition = condition::revisit_signal(client, &item.iri, kinds)
        .await?
        .map(|(_, signal)| json::ConditionState {
            met: signal == Signal::Met,
            unchecked: match signal {
                Signal::CannotCheck(_) => Some(signal.words()),
                _ => None,
            },
        });
    Ok((date, condition))
}

/// `urn:iki:ledger:{ledger}:item:{id}:revisit`.
#[derive(Clone)]
pub(super) struct RevisitEndpoint {
    pub(super) participants: Participants,
}

#[async_trait]
impl Endpoint for RevisitEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let need = match inv.request.verb {
            Verb::Source => Need::Read,
            Verb::Sink | Verb::Delete => Need::Write,
            other => return Err(unsupported("ledger-revisit", other)),
        };
        let client = StoreClient::new(inv, ledger_for(inv, need)?);
        let id = flight::part_id(inv)?;
        match inv.request.verb {
            Verb::Source => self.read(inv, &client, id).await,
            Verb::Sink => self.set(inv, &client, id).await,
            _ => self.remove(inv, &client, id).await,
        }
    }

    fn name(&self) -> &str {
        "ledger-revisit"
    }

    fn describe(&self) -> Description {
        Description::new("ledger-revisit")
            .title("A deferred item's revisit date")
            .summary(
                "Whether the item is deferred, and the calendar date it is due for review, or \
                 `no date` (ledger #4935). The date is an input to `items deferred=due \
                 as_of=`: nothing resumes the item when it passes, and a date on an item that \
                 is not deferred is ignored. The revisit condition is the condition resource's, \
                 with when=revisit.",
            )
            .verb(Verb::Meta)
            .action(read_action(
                ikigai_core::ActionSpec::new(Verb::Source)
                    .summary(
                        "Deferred or not, and the date, `no date`, or why the stored date \
                         cannot be checked. Needs `urn:cap:ledger:read:{ledger}`.",
                    )
                    .input(ledger_arg("item:{id}:revisit"))
                    .input(flight::item_id_input())
                    .input(as_arg(&WRITE_FACES))
                    .output(PLAIN)
                    .output(JSON),
            ))
            .action(write_scopes(
                ikigai_core::ActionSpec::new(Verb::Sink)
                    .summary(
                        "Replace the date of a deferred item (the body, YYYY-MM-DD), recorded \
                         as an edit. Refused \
                         (Conflict) on an item that is not deferred: defer it with \
                         `revisit_by=` instead. Needs `urn:cap:ledger:write:{ledger}`.",
                    )
                    .input(ledger_arg("item:{id}:revisit"))
                    .input(flight::item_id_input())
                    .input(
                        ArgSpec::new("content")
                            .summary(
                                "The date, a strict calendar date YYYY-MM-DD (an xsd:date, no \
                                 time and no zone), chosen by the caller: the body of the sink, \
                                 as `revisit_by=` is on the defer Sink.",
                            )
                            .class(v::ext::XSD_DATE),
                    )
                    .output(PLAIN),
                CAP_WRITE,
            ))
            .action(write_scopes(
                ikigai_core::ActionSpec::new(Verb::Delete)
                    .summary(
                        "Remove the date, recorded as an edit; the item stays deferred. Needs \
                         `urn:cap:ledger:write:{ledger}`.",
                    )
                    .input(ledger_arg("item:{id}:revisit"))
                    .input(flight::item_id_input())
                    .output(PLAIN),
                CAP_WRITE,
            ))
    }
}

/// The `editKind` of a date set on the revisit resource, and of its removal.
const EDIT_REVISIT: &str = "revisit";
const EDIT_UNREVISIT: &str = "unrevisit";

impl RevisitEndpoint {
    async fn read(
        &self,
        inv: &Invocation<'_>,
        client: &StoreClient<'_, '_>,
        id: &str,
    ) -> Result<Representation> {
        let want = wanted_face(inv, &WRITE_FACES)?;
        let item = require_item(client, id).await?;
        let short = item.short();
        let date = if item.deferred {
            read_date(client, &item.iri).await?
        } else {
            Date::None
        };
        let graph = client.ledger().graph();
        if want == JSON {
            let ledger = client.ledger();
            let doc = serde_json::json!({
                "schema": json::SCHEMA,
                "ledger": ledger.name(),
                "item": json::item_ref(ledger, item.number, &item.iri),
                "deferred": item.deferred,
                "revisit_by": match &date { Date::One(d) => Some(d.clone()), _ => None },
                "state": match &date {
                    Date::None => "undated",
                    Date::One(_) => "dated",
                    Date::Uncheckable(_) => "uncheckable",
                },
                "reason": match &date { Date::Uncheckable(why) => Some(why.clone()), _ => None },
            });
            return Ok(cached_in(
                json_repr(
                    serde_json::to_vec_pretty(&doc)
                        .map_err(|e| Error::Endpoint(format!("the revisit JSON: {e}")))?,
                ),
                &graph,
            ));
        }
        let text = match (&date, item.deferred) {
            (_, false) => format!("{short} is not deferred, so it has no revisit date.\n"),
            (Date::None, true) => format!("{short} is deferred, with no date.\n"),
            (Date::One(date), true) => format!("{short} is deferred, to revisit by {date}.\n"),
            (Date::Uncheckable(why), true) => format!(
                "{short} is deferred, and its revisit date cannot be checked, because {why}.\n"
            ),
        };
        Ok(cached_in(plain(text), &graph))
    }

    async fn set(
        &self,
        inv: &Invocation<'_>,
        client: &StoreClient<'_, '_>,
        id: &str,
    ) -> Result<Representation> {
        let date = parse_date_named(
            "content",
            "is the date the deferred item is due for review",
            inv.inline_str("content")?,
        )?;
        let now = now_ms(inv)?;
        let item = require_item(client, id).await?;
        let short = item.short();
        let not_deferred = || {
            Error::Conflict(format!(
                "{short} is not deferred, so a revisit date on it would be ignored; defer it \
                 with the date instead (sink {} item={short} revisit_by={date}). Nothing was \
                 written.",
                client.ledger().resource("defer")
            ))
        };
        if !item.deferred {
            return Err(not_deferred());
        }
        let who = attribution::resolve(inv, client, self.participants.as_deref(), Dates::None, now)
            .await?;
        // ★ Every operation needs the item still deferred, so a resume that lands between the
        // read and this write leaves nothing written, not even the event.
        let guard = format!("<{}> <{}> true .", item.iri, v::DEFERRED);
        let event = event_iri(&item.iri, "edit", now)?;
        let ops = vec![
            format!(
                "INSERT {{ {} }} WHERE {{ {} }}",
                client.in_graph(&edit_event_triples(
                    &event,
                    &item.iri,
                    EDIT_REVISIT,
                    &who,
                    now
                )),
                client.in_graph(&format!("{} {guard}", live(&item.iri)))
            ),
            revise(client, &item.iri, &event),
            touch_dated(client, &item.iri, now, None, &guard),
            replace_one_when(
                client,
                &item.iri,
                v::REVISIT_BY,
                &ikigai_store::sparql::typed_literal(&date, v::ext::XSD_DATE, "revisit_by")?,
                &guard,
            ),
        ];
        guarded_update(client, &[&item.iri], &batch(&ops)).await?;
        if read_date(client, &item.iri).await? != Date::One(date.clone()) {
            return Err(not_deferred());
        }
        Ok(plain(format!("{short} to revisit by {date}\n")))
    }

    async fn remove(
        &self,
        inv: &Invocation<'_>,
        client: &StoreClient<'_, '_>,
        id: &str,
    ) -> Result<Representation> {
        let now = now_ms(inv)?;
        let item = require_item(client, id).await?;
        let short = item.short();
        if read_date(client, &item.iri).await? == Date::None {
            return Err(Error::NotFound(format!(
                "{short} has no revisit date, so there is nothing to remove; nothing was written."
            )));
        }
        let who = attribution::resolve(inv, client, self.participants.as_deref(), Dates::None, now)
            .await?;
        guarded_update(
            client,
            &[&item.iri],
            &batch(&[
                retract(client, &item.iri, v::REVISIT_BY),
                touch_dated(client, &item.iri, now, None, ""),
                edit_event(client, &item.iri, EDIT_UNREVISIT, &who, now)?,
            ]),
        )
        .await?;
        Ok(plain(format!(
            "removed the revisit date from {short}; it stays deferred\n"
        )))
    }
}
