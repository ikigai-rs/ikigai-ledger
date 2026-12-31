//! The flight seams (ledger #775): an item's **lifecycle state** as a compare-and-set atom,
//! the **lifecycles** that say which states are legal, and the **assertions** a loop checks
//! after each step.
//!
//! ```text
//! urn:iki:ledger:lifecycle:{name}                      Source Exists  the legal states, in order
//! urn:iki:ledger:{ledger}:item:{id}:state              Source Sink    the one state; a CAS transition
//! urn:iki:ledger:{ledger}:item:{id}:state:{value}      Exists         is it in that state?
//! urn:iki:ledger:{ledger}:item:{id}:holder:{holder}    Exists         is it held by that holder?
//! urn:iki:ledger:{ledger}:item:{id}:closed             Exists         is it closed?
//! urn:iki:ledger:{ledger}:doctor                       Source         what is wrong; no repair
//! ```
//!
//! # ★ A transition is ONE store update
//!
//! kata-flight keeps state in `lifecycle:*` labels and moves an item by removing one label
//! and adding the next — two writes, so a crash or a race between them leaves two labels,
//! which its reaper then hunts for. This crate has label add and label remove as separate
//! Sinks too, and composing a transition out of them would reproduce that defect exactly
//! (`tests/lifecycle_state.rs` reproduces it). So the state Sink is its own resource and is a
//! **compare-and-set inside a single SPARQL update**: the `WHERE` holds only when the item is
//! in `from=` and, for an in-flight destination, open. With no solution the
//! `DELETE … INSERT` does nothing. The store holds its
//! write lock across one update's evaluation and insert, so two transitions from one state
//! cannot both apply.
//!
//! The update cannot say whether it applied, so it writes a **receipt** — a `ledger:stateToken`
//! minted for this transition — and reads it back: the token is ours, or another transition
//! won and the answer is a typed [`Error::Conflict`] naming the state the item is in now. A
//! state read alone could not tell two racers apart when both asked for the same `to=`.
//!
//! # A lifecycle may declare the moves
//!
//! When the ledger's lifecycle lists `ledger:movesTo`, a `(from, to)` pair it does not declare is
//! refused from the arguments alone, before anything is read or written. That one check is enough
//! for the write that follows because the compare-and-set pins the item to `from`: whatever a racer
//! did in between, the update leaves `from` or it does nothing (`tests/lifecycle_moves.rs` forces
//! it).
//!
//! # An event says which document allowed it
//!
//! A transition's event records `ledger:lifecycleVersion`, the version of the lifecycle that judged
//! it, in the same update (ledger #2864). A host loads one document at a time, so that is the
//! version of the [`Lifecycle`] the pair was just checked against. It is what lets a rename cross
//! two versions and still read back: `tests/lifecycle_version.rs` walks one.
//!
//! # The assertions are names, and Exists answers them
//!
//! A loop that has just claimed an item, moved it, or closed it asks `exists` on the name of
//! what should now be true, and stops the wave on `false` — so a skipped step is a failed
//! check rather than a narrated success (the contract's verification over narration, ledger
//! #808). Each is a pure read of the item, cached under the store's write threads like every
//! other read here, so a write to the ledger invalidates it and an unchanged ledger answers
//! from cache.

use super::*;

use crate::lifecycle::{self, Lifecycle, LifecycleState, Lifecycles, FILED};
use crate::sparql::iso8601;

/// The faces of the state resource: the state's name for a person or a script, the
/// [`json::StateDocument`] for a machine.
const STATE_FACES: [&str; 2] = [PLAIN, JSON];

/// The `id` binding every item part declares.
pub(super) fn item_id_input() -> ArgSpec {
    ArgSpec::new("id")
        .summary(
            "The item's number (`12`) or its opaque id. Not `key:{key}`: a key may contain `:`, \
             so it cannot be split from what follows it — reach a keyed item's parts through \
             its number or its IRI.",
        )
        .class(v::ext::XSD_STRING)
        .binding()
}

/// The item an item part names, from the grammar's `id` capture.
pub(super) fn part_id<'a>(inv: &'a Invocation<'_>) -> Result<&'a str> {
    inv.bindings.get("id").ok_or_else(|| {
        Error::Endpoint(
            "no `id` captured: this endpoint is bound to `urn:iki:ledger:{ledger}:item:{id}:…` \
             and was invoked without the grammar's capture"
                .to_string(),
        )
    })
}

/// What `ledger:state` holds for one item, read on its own.
struct Stored {
    /// Every `ledger:state` value, as stored.
    values: Vec<sparql::Binding>,
    /// `ledger:stateAt`, when readable.
    at: Option<u64>,
    /// `ledger:stateToken` — the receipt of the transition that set the state.
    tokens: Vec<String>,
}

async fn read_state(client: &StoreClient<'_, '_>, item: &str) -> Result<Stored> {
    let query = format!(
        "SELECT ?state ?at ?token WHERE {{ {} }}",
        client.in_graph(&format!(
            "BIND({subject} AS ?item)\n\
             OPTIONAL {{ ?item <{state}> ?state }}\n\
             OPTIONAL {{ ?item <{at}> ?at }}\n\
             OPTIONAL {{ ?item <{token}> ?token }}",
            subject = sparql::iri(item, "item")?,
            state = v::STATE,
            at = v::STATE_AT,
            token = v::STATE_TOKEN,
        ))
    );
    let mut stored = Stored {
        values: Vec::new(),
        at: None,
        tokens: Vec::new(),
    };
    for row in client.select(&query).await? {
        if let Some(value) = row.get("state") {
            if !stored.values.contains(value) {
                stored.values.push(value.clone());
            }
        }
        if let Some(at) = row.get("at").and_then(|b| model::millis(&b.value)) {
            stored.at = Some(stored.at.map_or(at, |was: u64| was.max(at)));
        }
        if let Some(token) = row.get("token") {
            if !stored.tokens.contains(&token.value) {
                stored.tokens.push(token.value.clone());
            }
        }
    }
    stored.values.sort_by(|a, b| a.value.cmp(&b.value));
    Ok(stored)
}

/// The state an item is in, against its ledger's lifecycle — or why it cannot be said.
///
/// ⚠ Only an out-of-band write reaches the error: two `ledger:state` values, or one this
/// lifecycle does not declare (a hand edit, an import, a ledger whose lifecycle changed).
fn current<'l>(
    lifecycle: &'l Lifecycle,
    item: &Item,
    values: &[sparql::Binding],
) -> std::result::Result<&'l LifecycleState, String> {
    match values {
        [] => Ok(lifecycle
            .state(FILED)
            .expect("every lifecycle declares `filed`")),
        [one] if one.kind == "uri" => lifecycle.state_by_iri(&one.value).ok_or_else(|| {
            format!(
                "{} holds the state `{}`, which the lifecycle `{}` does not declare",
                item.short(),
                one.value,
                lifecycle.name()
            )
        }),
        [one] => Err(format!(
            "{} holds the state {:?} as a literal; a state is one of the lifecycle `{}`'s IRIs",
            item.short(),
            one.value,
            lifecycle.name()
        )),
        several => Err(format!(
            "{} holds {} states ({}). No ledger write produces that — a transition is one \
             compare-and-set — so an out-of-band write did",
            item.short(),
            several.len(),
            several
                .iter()
                .map(|b| format!("`{}`", lifecycle::state_name(&b.value)))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The refusal for an item that is not where a transition expected it.
fn conflict(client: &StoreClient<'_, '_>, item: &Item, expected: &str, found: &str) -> Error {
    Error::Conflict(format!(
        "{} is in `{found}`, not `{expected}`. A transition is a compare-and-set: it names the \
         state it leaves, and another writer moved this item first. Re-read `{}` and \
         transition from there",
        item.short(),
        client
            .ledger()
            .resource(&format!("item:{}:state", item.number))
    ))
}

/// Diagnose a refused write from the current close facts, including a close that raced
/// the initial read. This read explains the refusal; the CAS guard decides it atomically.
async fn closed_transition_refusal(
    client: &StoreClient<'_, '_>,
    item: &Item,
    to: &LifecycleState,
) -> Result<Option<Error>> {
    let rows = client
        .select(&format!(
            "SELECT ?reason ?at WHERE {{ {} }}",
            client.in_graph(&format!(
                "<{}> <{}> <{}> . OPTIONAL {{ <{}> <{}> ?reason }} \
                 OPTIONAL {{ <{}> <{}> ?at }}",
                item.iri,
                v::STATUS,
                v::CLOSED,
                item.iri,
                v::CLOSED_REASON,
                item.iri,
                v::CLOSED_AT,
            ))
        ))
        .await?;
    Ok(rows.first().map(|row| {
        let reason = row
            .get("reason")
            .map(|b| {
                format!(
                    " ({})",
                    b.value.rsplit(['#', '/']).next().unwrap_or(&b.value)
                )
            })
            .unwrap_or_default();
        let when = row
            .get("at")
            .map(|b| b.value.clone())
            .unwrap_or_else(|| "an unknown time".to_string());
        Error::Conflict(format!(
            "{} is closed{reason} at {when}: cannot transition into in-flight state `{}`. \
             Reopen it first (`sink {} item={}`) if there is more to do",
            item.short(),
            to.name,
            client.ledger().resource("reopen"),
            item.number
        ))
    }))
}

/// The compare-and-set, as ONE update: the `WHERE` holds only while the item is in exactly
/// `from` and open if `to` is in flight. The old state, receipt, stamp and `dcterms:modified`
/// are replaced in the
/// same operation.
///
/// ⚠ `dcterms:modified` is in this update rather than a second operation of the batch: an
/// operation after a failed guard still runs, so a separate `touch` would stamp an item that
/// a lost race never changed.
///
/// `event` is the transition's edit event (ledger #2819), inserted by the same operation
/// under the same compare-and-set, so a transition that loses records nothing.
///
/// ★ The `WHERE` binds `?left`, the state the item is leaving, for `event` to record as its
/// `ledger:stateFrom` (ledger #2841): a value this update found, never one read before it, so a
/// chain of events cannot disagree with the moves that wrote it (the 0.14.x races, ledger #2764,
/// #2766). An item in `filed` holds no state, and `from` is then its IRI.
///
/// `claimed` is the date an import principal gave the move at its source (ledger #2934): the
/// state is entered then, and `modified` moves only forward to it ([`touch_dated`]), in a
/// second operation of the same update that lands only with the move's token.
#[allow(clippy::too_many_arguments)] // reason: one SPARQL update's inputs, each distinct
fn cas(
    client: &StoreClient<'_, '_>,
    item: &str,
    from: &LifecycleState,
    to: &LifecycleState,
    token: &str,
    event: &str,
    claimed: Option<u64>,
    now: u64,
) -> String {
    let mut guard = if from.name == FILED {
        format!("FILTER NOT EXISTS {{ <{item}> <{}> ?any }}", v::STATE)
    } else {
        format!(
            "<{item}> <{state}> <{from}> .\n\
             FILTER NOT EXISTS {{ <{item}> <{state}> ?other . FILTER(?other != <{from}>) }}",
            state = v::STATE,
            from = from.iri,
        )
    };
    // Only entry into flight requires open work. A close leaves state independent,
    // and moving closed work out of flight must remain possible.
    if to.in_flight {
        guard.push_str(&format!("\n<{item}> <{}> <{}> .", v::STATUS, v::OPEN));
    }
    // An undated move stamps `modified` here, as every write does; a dated one leaves it to the
    // forward-only stamp after it.
    let (stamp, was, read) = match claimed {
        None => (
            format!(" ; <{}> {}", v::ext::MODIFIED, datetime(now)),
            format!(" <{item}> <{}> ?m .", v::ext::MODIFIED),
            format!("\nOPTIONAL {{ <{item}> <{}> ?m }}", v::ext::MODIFIED),
        ),
        Some(_) => (String::new(), String::new(), String::new()),
    };
    let mut insert = format!(
        "<{item}> <{token_p}> {token} ; <{at}> {when}{stamp} .",
        token_p = v::STATE_TOKEN,
        token = literal(token),
        at = v::STATE_AT,
        when = datetime(claimed.unwrap_or(now)),
    );
    if to.name != FILED {
        insert.push_str(&format!("\n<{item}> <{}> <{}> .", v::STATE, to.iri));
    }
    insert.push_str(event);
    let update = format!(
        "DELETE {{ {delete} }}\nINSERT {{ {insert} }}\nWHERE {{ {where_} }}",
        delete = client.in_graph(&format!(
            "<{item}> <{state}> ?s . <{item}> <{token}> ?t . <{item}> <{at}> ?a .{was}",
            state = v::STATE,
            token = v::STATE_TOKEN,
            at = v::STATE_AT,
        )),
        insert = client.in_graph(&insert),
        where_ = client.in_graph(&format!(
            "<{item}> <{type_}> <{class}> .\n{guard}\n\
             OPTIONAL {{ <{item}> <{state}> ?s }}\n\
             OPTIONAL {{ <{item}> <{token}> ?t }}\n\
             OPTIONAL {{ <{item}> <{at}> ?a }}{read}\n\
             BIND(COALESCE(?s, <{filed}>) AS ?left)",
            type_ = v::ext::TYPE,
            class = v::ITEM_CLASS,
            state = v::STATE,
            token = v::STATE_TOKEN,
            at = v::STATE_AT,
            filed = from.iri,
        )),
    );
    if claimed.is_none() {
        return update;
    }
    // Only when the move landed: its token is on the item.
    let landed = format!("<{item}> <{}> {} .", v::STATE_TOKEN, literal(token));
    batch(&[update, touch_dated(client, item, now, claimed, &landed)])
}

/// A state name a caller wrote, checked against the ledger's lifecycle.
pub(super) fn named_state<'l>(
    lifecycle: &'l Lifecycle,
    arg: &str,
    name: &str,
) -> Result<&'l LifecycleState> {
    lifecycle.state(name).ok_or_else(|| Error::InvalidArgument {
        name: arg.to_string(),
        detail: format!(
            "`{name}` is not a state of the lifecycle `{}` this ledger uses; one of {} \
             (see `{}`)",
            lifecycle.name(),
            lifecycle.legal(),
            lifecycle.iri()
        ),
    })
}

/// The refusal for a pair the lifecycle does not declare, and every move it does from `from`.
///
/// ★ A `Conflict`, not an `InvalidArgument`: each argument is a good state of this lifecycle, and
/// it is the state machine that says no, like a closed item refusing to enter flight. A caller
/// that named a bad value hears `InvalidArgument` from [`named_state`].
fn undeclared_move(lifecycle: &Lifecycle, from: &LifecycleState, to: &LifecycleState) -> Error {
    let legal = if from.moves_to.is_empty() {
        format!("It allows no move out of `{}`", from.name)
    } else {
        format!(
            "From `{}` it allows moves to {}",
            from.name,
            from.moves_to
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    Error::Conflict(format!(
        "The lifecycle `{}` declares no move from `{}` to `{}`, so nothing was written. {legal} \
         (see `{}`)",
        lifecycle.name(),
        from.name,
        to.name,
        lifecycle.iri()
    ))
}

/// The state document, for a read or a transition's answer.
fn state_document(
    client: &StoreClient<'_, '_>,
    item: &Item,
    lifecycle: &Lifecycle,
    state: &LifecycleState,
    since: Option<u64>,
) -> json::StateDocument {
    let ledger = client.ledger();
    json::StateDocument {
        schema: json::SCHEMA,
        ledger: ledger.name().to_string(),
        item: json::item_ref(ledger, item.number, &item.iri),
        lifecycle: lifecycle.name().to_string(),
        state: state.name.clone(),
        in_flight: state.in_flight,
        drain: state.drain.clone(),
        since: since.map(iso8601),
        outcome: None,
        from: None,
    }
}

// --------------------------------------------------------------------------- state

/// `urn:iki:ledger:{ledger}:item:{id}:state` — the one state an item is in, and the
/// compare-and-set that moves it.
#[derive(Clone)]
pub(super) struct StateEndpoint {
    pub(super) lifecycles: Arc<Lifecycles>,
    pub(super) participants: super::Participants,
    pub(super) tokens: replay::Tokens,
}

#[async_trait]
impl Endpoint for StateEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let need = match inv.request.verb {
            Verb::Source => Need::Read,
            Verb::Sink => Need::Write,
            other => return Err(unsupported("ledger-item-state", other)),
        };
        let client = StoreClient::new(inv, ledger_for(inv, need)?);
        let lifecycle = self.lifecycles.for_ledger(client.ledger());
        let want = wanted_face(inv, &STATE_FACES)?;
        let id = part_id(inv)?;
        match inv.request.verb {
            Verb::Source => {
                let item = require_item(&client, id).await?;
                let stored = read_state(&client, &item.iri).await?;
                let state = current(lifecycle, &item, &stored.values).map_err(|why| {
                    Error::Endpoint(format!(
                        "{why}. The item's state cannot be answered until it is repaired, which \
                         is one SPARQL UPDATE over this ledger's graph; `{}` lists every such \
                         item",
                        client.ledger().resource("doctor")
                    ))
                })?;
                if want == JSON {
                    let doc = state_document(&client, &item, lifecycle, state, stored.at);
                    return Ok(json_face(json::render(&doc)?));
                }
                face(format!("{}\n", state.name), None, PLAIN)
            }
            Verb::Sink => {
                // ★ A request token (ledger #4061) is scoped to this item's state resource:
                // a retry under it answers the first transition, and a racer, or the same
                // caller under another token, still meets the compare-and-set's Conflict.
                under_token!(
                    inv,
                    &client,
                    &format!("item:{id}:state"),
                    &self.tokens,
                    |token| self
                        .transition(inv, &client, lifecycle, want, id, token)
                        .await
                )
            }
            other => Err(unsupported("ledger-item-state", other)),
        }
    }

    fn name(&self) -> &str {
        "ledger-item-state"
    }

    fn describe(&self) -> Description {
        let names = self.lifecycles.state_names();
        let state_arg = |name: &'static str, summary: &str| {
            ArgSpec::new(name)
                .summary(format!(
                    "{summary} A state of the ledger's lifecycle (`urn:iki:ledger:lifecycle:{{name}}`); \
                     `{FILED}` is the state of an item that holds none."
                ))
                .class(v::ext::XSD_STRING)
                .one_of(names.iter().copied())
        };
        Description::new("ledger-item-state")
            .title("An item's lifecycle state")
            .summary(
                "The ONE lifecycle state an item is in (`filed` when it holds none), and the \
                 transition that moves it: a compare-and-set in a single store update, so two \
                 writers moving one item cannot both succeed and an interrupted transition \
                 leaves the old state or the new one, never both.",
            )
            .verb(Verb::Meta)
            .action(read_action(
                ikigai_core::ActionSpec::new(Verb::Source)
                    .input(ledger_arg("item:{id}:state"))
                    .summary(
                        "The state's name in text; in JSON, also the lifecycle, whether the \
                         state is in flight, its drain, and when the item entered it.",
                    )
                    .input(item_id_input())
                    .input(as_arg(&STATE_FACES))
                    .output(PLAIN)
                    .output(JSON),
            ))
            .action(write_scopes(
                replay::declare(
                    ikigai_core::ActionSpec::new(Verb::Sink),
                    self.tokens.window,
                    "the move",
                )
                    .input(ledger_arg("item:{id}:state"))
                    .summary(
                        "Move the item from `from` to `to` — only if it is in `from` now. A \
                         mismatch is a Conflict naming the state it is in; a `to` outside the \
                         lifecycle is refused before anything is written. When the lifecycle \
                         declares moves (`ledger:movesTo`), a pair it does not declare is a \
                         Conflict naming every legal move from `from`, also before anything is \
                         written. A closed item refuses entry into an in-flight state, with a \
                         Conflict naming its close. `from` is a state precondition, not a \
                         request ID: a resend after a move conflicts, and after a cycle back \
                         to `from` can move again. A resend under `idempotency-key` answers \
                         the first transition instead (ledger #4061); a different caller, or \
                         another token, still meets the Conflict.",
                    )
                    .input(item_id_input())
                    .input(state_arg("to", "The state to move the item to."))
                    .input(state_arg(
                        "from",
                        "The state the item must be in now — the compare half of the \
                         compare-and-set.",
                    ))
                    .input(
                        ArgSpec::new("content")
                            .summary(
                                "An optional note, recorded as a comment when the item moves — \
                                 where a pipe's value lands.",
                            )
                            .class(v::ext::XSD_STRING)
                            .optional(),
                    )
                    .input(
                        ArgSpec::new("author")
                            .summary("Who wrote the note.")
                            .class(v::ext::XSD_STRING)
                            .optional(),
                    )
                    .input(
                        ArgSpec::new("created")
                            .summary(
                                "When the item moved at its source, for an import principal (ledger:Importer in the host's participants graph) only: an xsd:dateTime no later than now and no earlier than the item's filing. Dates the state event, the state's entry and a note, marked createdSource import, and moves the item's modified only forward to it (ledger #2934). Anyone else sending it is refused.",
                            )
                            .class(v::ext::XSD_DATETIME)
                            .optional(),
                    )
                    .input(as_arg(&STATE_FACES))
                    .output(PLAIN)
                    .output(JSON),
                CAP_WRITE,
            ))
    }
}

impl StateEndpoint {
    /// The transition a state Sink asks for, under its request token when it carries one.
    async fn transition(
        &self,
        inv: &Invocation<'_>,
        client: &StoreClient<'_, '_>,
        lifecycle: &Lifecycle,
        want: &str,
        id: &str,
        token: Option<&replay::Token>,
    ) -> Result<Representation> {
        // Refuse an unreadable note before changing the state.
        inv.optional_str("content")?;
        // Every argument is checked before anything is read or written.
        let to = named_state(lifecycle, "to", inv.inline_str("to")?)?;
        let from = named_state(lifecycle, "from", inv.inline_str("from")?)?;
        if !lifecycle.allows_move(from, to) {
            return Err(undeclared_move(lifecycle, from, to));
        }
        let now = now_ms(inv)?;
        let item = require_item(client, id).await?;
        let who =
            attribution::resolve(inv, client, self.participants.as_deref(), Dates::Event, now)
                .await?;
        // ★ An import principal may date a move at its source (ledger #2934), as it may
        // date a comment or a close: the event and a note carry the date, and
        // `modified` moves only forward to it. Anyone else is refused.
        let claimed = attribution::resolve_claimed(
            inv,
            client,
            self.participants.as_deref(),
            "created",
            "a state move",
            item.created,
            now,
        )
        .await?;
        let who = Attribution {
            created: claimed,
            ..who
        };

        // The cheap half first: an item already somewhere else is refused without a
        // write, because a no-op update still cuts every cached read of the ledger.
        // This read proves nothing about the update below — the update's own guard
        // is what holds against a racer.
        let before = read_state(client, &item.iri).await?;
        match current(lifecycle, &item, &before.values) {
            Ok(state) if state.name == from.name => {}
            Ok(state) => return Err(conflict(client, &item, &from.name, &state.name)),
            Err(why) => {
                return Err(Error::Conflict(format!(
                    "{why}, so it is not in `{}` and no transition can name the state \
                     it leaves. Repair the item with one SPARQL UPDATE over this \
                     ledger's graph",
                    from.name
                )))
            }
        }

        let outcome = if to.name == from.name {
            // Nothing to move: answered without a write, for the reason above.
            "unchanged"
        } else {
            "transitioned"
        };
        // ★ The answer is rendered before the write, so the token's record rides in the
        // compare-and-set's own update (ledger #4061): the move and its record land together
        // or not at all, and a retry can never find the move without the record.
        let answer = if want == JSON {
            let since = if outcome == "unchanged" {
                before.at
            } else {
                Some(claimed.unwrap_or(now))
            };
            let mut doc = state_document(client, &item, lifecycle, to, since);
            doc.outcome = Some(outcome.to_string());
            doc.from = Some(from.name.clone());
            json_repr(json::render(&doc)?)
        } else {
            plain(if outcome == "unchanged" {
                format!("{} {} (unchanged)\n", item.short(), to.name)
            } else {
                format!("{} {} (was {})\n", item.short(), to.name, from.name)
            })
        };
        if let Some(token) = token {
            token.on_item(&item.iri);
        }

        if outcome == "transitioned" {
            let receipt = mint_id(client.ledger(), now)?;
            let node = event_iri(client.ledger(), &item.iri, "edit", now)?;
            let mut event = edit_event_triples(&node, &item.iri, "state", &who, now);
            event.push_str(&format!(
                "\n<{node}> <{}> ?left ; <{}> <{}> ; <{}> {} .",
                v::STATE_FROM,
                v::STATE_TO,
                to.iri,
                v::LIFECYCLE_VERSION,
                literal(lifecycle.version()),
            ));
            if let Some(token) = token {
                event.push_str(&token.triples(&answer, now));
            }
            // Maintained in full (round 8 point 3): a state move may change the status.
            client
                .update_moving(
                    &super::batch(&[
                        cas(client, &item.iri, from, to, &receipt, &event, claimed, now),
                        // The move's item revision (ledger #4199), once its event is in.
                        super::revise(client, &item.iri, &node),
                    ]),
                    &[&item.iri],
                )
                .await?;
            let after = read_state(client, &item.iri).await?;
            if after.tokens != [receipt.clone()] {
                if to.in_flight {
                    if let Some(refusal) = closed_transition_refusal(client, &item, to).await? {
                        return Err(refusal);
                    }
                }
                let found = current(lifecycle, &item, &after.values)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|why| why);
                return Err(conflict(client, &item, &from.name, &found));
            }
            // ⚠ The note is a second update, after the move: should it fail, the move and
            // its record stand, and a retry under the token answers the move without
            // posting the note.
            if let Some(note) = inv.optional_str("content")? {
                if !note.trim().is_empty() {
                    write_comment(client, &item.iri, note.trim(), &who, now).await?;
                }
            }
        }
        Ok(answer)
    }
}

// ---------------------------------------------------------------------- assertions

/// Which assertion an [`AssertionEndpoint`] answers.
#[derive(Clone, Copy)]
pub(super) enum Assertion {
    /// `…:item:{id}:state:{value}`.
    State,
    /// `…:item:{id}:holder:{holder}`.
    Holder,
    /// `…:item:{id}:closed`.
    Closed,
}

impl Assertion {
    fn id(self) -> &'static str {
        match self {
            Assertion::State => "ledger-item-state-is",
            Assertion::Holder => "ledger-item-holder-is",
            Assertion::Closed => "ledger-item-closed",
        }
    }

    /// The tail of this assertion's IRI after the ledger segment — what its `ledger`
    /// summary names, so the summary is true of this resource and not a sibling's.
    fn path(self) -> &'static str {
        match self {
            Assertion::State => "item:{id}:state:{value}",
            Assertion::Holder => "item:{id}:holder:{holder}",
            Assertion::Closed => "item:{id}:closed",
        }
    }
}

/// An assertion about one item, answered by `Exists`: `true` when it holds now, `false`
/// when it does not — including when there is no such item, since "item 12 is closed" is
/// false of an item that does not exist.
///
/// ⚠ Only those two answers are booleans. A denial, a missing store, an item present but
/// unreadable, and a state name the ledger's lifecycle does not declare are ERRORS: a loop
/// reading `false` stops the wave, and a typo in the state it checks for must not read as
/// "the item is not in that state".
#[derive(Clone)]
pub(super) struct AssertionEndpoint {
    pub(super) assertion: Assertion,
    pub(super) lifecycles: Arc<Lifecycles>,
}

#[async_trait]
impl Endpoint for AssertionEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        if inv.request.verb != Verb::Exists {
            return Err(unsupported(self.assertion.id(), inv.request.verb));
        }
        let client = StoreClient::new(inv, ledger_for(inv, Need::Read)?);
        let id = part_id(inv)?;
        let lifecycle = self.lifecycles.for_ledger(client.ledger());
        // Checked before the item is read, so a typo is refused even for an item that is
        // not there.
        let wanted_state = match self.assertion {
            Assertion::State => {
                let value = inv.bindings.get("value").unwrap_or_default();
                Some(named_state(lifecycle, "value", value)?)
            }
            _ => None,
        };
        let item = match require_item(&client, id).await {
            Ok(item) => item,
            Err(Error::NotFound(_)) => return face("false\n".to_string(), None, PLAIN),
            Err(other) => return Err(other),
        };
        let holds = match self.assertion {
            Assertion::State => {
                let wanted = wanted_state.expect("checked above");
                match item.state_values.as_slice() {
                    [] => wanted.name == FILED,
                    [one] => one.kind == "uri" && one.value == wanted.iri,
                    _ => false,
                }
            }
            Assertion::Holder => {
                let holder = inv.bindings.get("holder").unwrap_or_default();
                match holder {
                    "none" => item.claimed_by.is_none(),
                    "any" => item.claimed_by.is_some(),
                    name => item.claimed_by.as_deref() == Some(name),
                }
            }
            Assertion::Closed => !item.open,
        };
        face(
            if holds { "true\n" } else { "false\n" }.to_string(),
            None,
            PLAIN,
        )
    }

    fn name(&self) -> &str {
        self.assertion.id()
    }

    fn describe(&self) -> Description {
        let (title, summary, value) = match self.assertion {
            Assertion::State => (
                "Is the item in this state?",
                "`true` when the item is in exactly this lifecycle state — `filed` when it holds \
                 none — and `false` otherwise, including when there is no such item. A state \
                 the ledger's lifecycle does not declare is refused, so a typo cannot read as \
                 `false`.",
                Some(
                    ArgSpec::new("value")
                        .summary("A state of the ledger's lifecycle.")
                        .class(v::ext::XSD_STRING)
                        .one_of(self.lifecycles.state_names())
                        .binding(),
                ),
            ),
            Assertion::Holder => (
                "Is the item held by this holder?",
                "`true` when the item's claim is held by exactly this holder, `false` otherwise. \
                 `none` asks whether it is unclaimed and `any` whether anyone holds it — the \
                 `holder=` filter's keywords, which is why no holder may be called either. An \
                 expired lease is still held: it is never silently free.",
                Some(
                    ArgSpec::new("holder")
                        .summary(
                            "The holder's name, `none` or `any`. The rest of the IRI, so a \
                             holder that is itself an IRI may be used as it stands.",
                        )
                        .class(v::ext::XSD_STRING)
                        .binding(),
                ),
            ),
            Assertion::Closed => (
                "Is the item closed?",
                "`true` when the item is closed, `false` when it is open or there is no such \
                 item.",
                None,
            ),
        };
        let mut spec = ikigai_core::ActionSpec::new(Verb::Exists)
            .input(ledger_arg(self.assertion.path()))
            .summary(summary)
            .input(item_id_input());
        if let Some(value) = value {
            spec = spec.input(value);
        }
        Description::new(self.assertion.id())
            .title(title)
            .summary(format!(
                "{summary} An assertion a loop checks after each step, so a skipped step stops \
                 the wave instead of being narrated as done."
            ))
            .verb(Verb::Meta)
            .action(read_action(spec.output(PLAIN)))
    }
}

// ----------------------------------------------------------------------- lifecycle

/// `urn:iki:ledger:lifecycle:{name}` — a lifecycle this host offers, as a resource.
#[derive(Clone)]
pub(super) struct LifecycleEndpoint {
    pub(super) lifecycles: Arc<Lifecycles>,
}

#[async_trait]
impl Endpoint for LifecycleEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        let name = inv.bindings.get("name").ok_or_else(|| {
            Error::Endpoint("no `name` captured from `urn:iki:ledger:lifecycle:{name}`".to_string())
        })?;
        let lifecycle = self.lifecycles.get(name).ok_or_else(|| {
            Error::NotFound(format!(
                "no lifecycle `{name}`; this host offers {}",
                self.lifecycles.names().join(", ")
            ))
        })?;
        match inv.request.verb {
            Verb::Exists => Ok(plain("true\n").cacheable()),
            Verb::Source => {
                let want = wanted_face(inv, &FACES)?;
                // Pure: a lifecycle is configuration the host registered at boot and reads
                // no state, so it is cacheable with no thread — `ledger-policy`'s shape.
                if want == TURTLE {
                    return Ok(Representation::new(
                        ReprType::new(TURTLE).with_param("charset", "utf-8"),
                        model::turtle(lifecycle.graph())?,
                    )
                    .cacheable());
                }
                Ok(plain(lifecycle.plain()).cacheable())
            }
            other => Err(unsupported("ledger-lifecycle", other)),
        }
    }

    fn name(&self) -> &str {
        "ledger-lifecycle"
    }

    fn describe(&self) -> Description {
        let name_input = || {
            ArgSpec::new("name")
                .summary(format!(
                    "The lifecycle's name. This host offers: {}.",
                    self.lifecycles.names().join(", ")
                ))
                .class(v::ext::XSD_STRING)
                .one_of(self.lifecycles.names())
                .binding()
        };
        Description::new("ledger-lifecycle")
            .title("A lifecycle")
            .summary(
                "The legal states of an item, in order: which are in flight (worked under a \
                 claim) and, for every other state, the drain that owns an item parked there. \
                 `filed` is the state of an item that holds none, and a lifecycle may declare \
                 which moves are legal. Each ledger uses one, fixed by the host; \
                 `urn:iki:ledger:{ledger}:item:{id}:state` enforces it.",
            )
            .verb(Verb::Meta)
            .action(
                ikigai_core::ActionSpec::new(Verb::Source)
                    .summary("The states, in order, with what each one means.")
                    .requires(CAP_READ)
                    .input(name_input())
                    .input(as_arg(&FACES))
                    .output(PLAIN)
                    .output(TURTLE),
            )
            .action(
                ikigai_core::ActionSpec::new(Verb::Exists)
                    .summary("Whether this host offers a lifecycle by that name.")
                    .requires(CAP_READ)
                    .input(name_input())
                    .output(PLAIN),
            )
    }
}

// -------------------------------------------------------------------------- doctor

/// The doctor's stored queries, in the order they run and report. Each is a SELECT over one
/// ledger's graph with `$GRAPH`, `$IN_FLIGHT`, `$STATES` and `$NOW` filled in as RDF terms, and
/// `$IN_GRACE` and `$GRACE_ENDS` with the grace after an answer (ledger #5301).
const CHECKS: [(&str, &str); 9] = [
    ("orphaned", include_str!("../doctor/orphaned.rq")),
    ("abandoned", include_str!("../doctor/abandoned.rq")),
    ("lease-expired", include_str!("../doctor/lease_expired.rq")),
    ("unknown-state", include_str!("../doctor/unknown_state.rq")),
    ("two-states", include_str!("../doctor/two_states.rq")),
    (
        "awaiting-closed",
        include_str!("../doctor/awaiting_closed.rq"),
    ),
    (
        "awaiting-stale",
        include_str!("../doctor/awaiting_stale.rq"),
    ),
    (
        "question-stale",
        include_str!("../doctor/question_stale.rq"),
    ),
    (
        "priority-duplicate",
        include_str!("../doctor/priority_duplicate.rq"),
    ),
];

/// When the doctor's answer next changes with nothing written.
const NEXT_EXPIRY: &str = include_str!("../doctor/next_expiry.rq");

/// A stored query with its placeholders filled.
///
/// ⚠ `$NAME` is also how SPARQL spells a variable, so a placeholder left unfilled would not
/// fail to parse — `GRAPH $GRAPH` would quietly mean "any graph". Every query is therefore
/// checked for a placeholder left over, and refuses rather than running.
fn fill(
    query: &str,
    client: &StoreClient<'_, '_>,
    lifecycle: &Lifecycle,
    now: u64,
) -> Result<String> {
    let list = |states: Vec<&LifecycleState>| {
        states
            .iter()
            .map(|s| format!("<{}>", s.iri))
            .collect::<Vec<_>>()
            .join(", ")
    };
    // The grace after an answer (ledger #5301) first: its pattern is the shared rule, and it
    // carries `$NOW`, filled below.
    let filled = query
        .replace("$IN_GRACE", &model::in_answer_grace("?item", "$NOW"))
        .replace("$GRACE_ENDS", &model::answer_grace("?item", "?expires"))
        .replace("$GRAPH", &format!("<{}>", client.ledger().graph()))
        .replace(
            "$IN_FLIGHT",
            &list(lifecycle.states().iter().filter(|s| s.in_flight).collect()),
        )
        .replace("$STATES", &list(lifecycle.states().iter().collect()))
        .replace("$NOW", &datetime(now));
    for placeholder in [
        "$GRAPH",
        "$IN_FLIGHT",
        "$STATES",
        "$NOW",
        "$IN_GRACE",
        "$GRACE_ENDS",
    ] {
        if filled.contains(placeholder) {
            return Err(Error::Endpoint(format!(
                "a doctor query still carries `{placeholder}` after filling"
            )));
        }
    }
    Ok(filled)
}

/// `urn:iki:ledger:{ledger}:doctor` — read-only, every problem at once, a remedy for each,
/// and nothing repaired.
#[derive(Clone)]
pub(super) struct DoctorEndpoint {
    pub(super) lifecycles: Arc<Lifecycles>,
    /// The evidence kinds this host registers, for the condition checks (ledger #4825).
    pub(super) kinds: super::condition::Kinds,
}

#[async_trait]
impl Endpoint for DoctorEndpoint {
    async fn invoke(&self, inv: &Invocation<'_>) -> Result<Representation> {
        if inv.request.verb != Verb::Source {
            return Err(unsupported("ledger-doctor", inv.request.verb));
        }
        let client = StoreClient::new(inv, ledger_for(inv, Need::Read)?);
        let want = wanted_face(inv, &STATE_FACES)?;
        let lifecycle = self.lifecycles.for_ledger(client.ledger());
        let clock = ReadClock::read(inv)?;
        let now = clock.now;
        let awaiting_age =
            crate::claim::parse_lease(inv.optional_str("awaiting-age")?.unwrap_or("24h"))
                .map_err(|error| match error {
                    Error::InvalidArgument { detail, .. } => Error::InvalidArgument {
                        name: "awaiting-age".to_string(),
                        detail,
                    },
                    other => other,
                })?
                .millis;
        let question_age =
            crate::claim::parse_lease(inv.optional_str("question-age")?.unwrap_or("24h"))
                .map_err(|error| match error {
                    Error::InvalidArgument { detail, .. } => Error::InvalidArgument {
                        name: "question-age".to_string(),
                        detail,
                    },
                    other => other,
                })?
                .millis;
        let mut awaiting_deadline: Option<u64> = None;
        let ledger = client.ledger().clone();
        let claim = ledger.resource("claim");
        let name_of = |value: &str| match lifecycle.state_by_iri(value) {
            Some(state) => state.name.clone(),
            None => lifecycle::state_name(value),
        };

        let mut problems: Vec<json::Problem> = Vec::new();
        for (check, query) in CHECKS {
            let rows = client
                .select(&fill(query, &client, lifecycle, now)?)
                .await?;
            // One problem per item: a query row per state, folded.
            let mut by_item: Vec<(String, i64, Vec<sparql::Row>)> = Vec::new();
            for row in rows {
                if check == "awaiting-stale" || check == "question-stale" {
                    let age = if check == "question-stale" {
                        question_age
                    } else {
                        awaiting_age
                    };
                    let Some(since) = row.get("since").and_then(|b| model::millis(&b.value)) else {
                        continue;
                    };
                    // Strictly older than the threshold. Saturation also keeps future
                    // stamps from becoming overdue through unsigned subtraction.
                    if now.saturating_sub(since) <= age {
                        if let Some(deadline) =
                            since.checked_add(age).and_then(|t| t.checked_add(1))
                        {
                            awaiting_deadline =
                                Some(awaiting_deadline.map_or(deadline, |was| was.min(deadline)));
                        }
                        continue;
                    }
                }
                let (Some(item), Some(number)) = (
                    row.get("item").map(|b| b.value.clone()),
                    row.get("number").and_then(|b| b.as_i64()),
                ) else {
                    continue;
                };
                match by_item.iter_mut().find(|(iri, _, _)| *iri == item) {
                    Some((_, _, rows)) => rows.push(row),
                    None => by_item.push((item, number, vec![row])),
                }
            }
            for (iri, number, rows) in by_item {
                let short = ledger.number(number);
                let holder = rows[0].get("holder").map(|b| b.value.clone());
                let mut states: Vec<String> = rows
                    .iter()
                    .filter_map(|r| r.get("state"))
                    .map(|b| name_of(&b.value))
                    .collect();
                states.dedup();
                let expires = rows[0]
                    .get("expires")
                    .and_then(|b| model::millis(&b.value))
                    .map(iso8601);
                let state_word = states.first().cloned().unwrap_or_else(|| FILED.to_string());
                let state_part = format!("{}:item:{number}:state", ledger.prefix());
                let (detail, remedy) = match check {
                    "orphaned" => (
                        format!(
                            "{short} is held by {} ({}) in `{state_word}`, which is not in flight",
                            holder.as_deref().unwrap_or("?"),
                            // No recorded kind is a claim from before kinds, read as a machine's.
                            match rows[0]
                                .get("kind")
                                .and_then(|b| crate::claim::ClaimKind::from_iri(&b.value))
                            {
                                Some(crate::claim::ClaimKind::Agent) => "an agent claim",
                                _ => "a machine claim",
                            }
                        ),
                        format!(
                            "release it (`delete {claim} item={number}`), or move it into flight \
                             (`sink {state_part} from={state_word} to=<an in-flight state>`)"
                        ),
                    ),
                    "abandoned" => (
                        format!(
                            "{short} is in `{state_word}`, which is in flight, and nobody holds it"
                        ),
                        format!(
                            "claim it (`sink {claim} item={number}`), or move it out of flight \
                             (`sink {state_part} from={state_word} to=<a drained state>`)"
                        ),
                    ),
                    "lease-expired" => (
                        format!(
                            "{short}'s lease for {} expired at {}",
                            holder.as_deref().unwrap_or("?"),
                            expires.as_deref().unwrap_or("?")
                        ),
                        format!(
                            "take it over (`sink {claim} item={number} takeover=true from={}`), \
                             or release it (`delete {claim} item={number}`)",
                            holder.as_deref().unwrap_or("<holder>")
                        ),
                    ),
                    "unknown-state" => (
                        format!(
                            "{short} holds the state {}, which the lifecycle `{}` does not declare",
                            states
                                .iter()
                                .map(|s| format!("`{s}`"))
                                .collect::<Vec<_>>()
                                .join(", "),
                            lifecycle.name()
                        ),
                        format!(
                            "no transition can name it as `from`: set a state of `{}` with one \
                             SPARQL UPDATE over `{}`",
                            lifecycle.iri(),
                            ledger.graph()
                        ),
                    ),
                    "awaiting-stale" => {
                        let since = rows[0]
                            .get("since")
                            .and_then(|b| model::millis(&b.value))
                            .expect("candidate timestamp checked above");
                        let seconds = now.saturating_sub(since) / 1_000;
                        let waited = format!(
                            "{}h {}m {}s",
                            seconds / 3_600,
                            seconds / 60 % 60,
                            seconds % 60
                        );
                        let inferred = rows[0].get("inferred").is_some_and(|b| b.value == "true");
                        (
                            format!("{short} {} its dispatcher for {}{waited} (since {}){}",
                                if inferred { "appears to have awaited" } else { "has awaited" },
                                if inferred { "at least " } else { "" },
                                iso8601(since),
                                if inferred { "; inferred from the newest comment" } else { "" }),
                            format!("check the evidence, then close (`sink {} item={number}`) or reject (`sink {} item={number} rejects=true content=<reason>`)", ledger.resource("close"), ledger.resource("comment")),
                        )
                    }
                    "question-stale" => {
                        // By the question's age (ledger #5263): the oldest waiting question
                        // leads, since the query orders by it. Its lease is not mentioned: a
                        // holder waiting on a person is not expected to renew it.
                        let since = rows[0]
                            .get("since")
                            .and_then(|b| model::millis(&b.value))
                            .expect("candidate timestamp checked above");
                        let seconds = now.saturating_sub(since) / 1_000;
                        let question = rows[0]
                            .get("question")
                            .map(|b| b.value.clone())
                            .unwrap_or_else(|| "?".to_string());
                        (
                            format!(
                                "{short}'s question {question} from {} has waited for an answer \
                                 for {}h {}m {}s (since {})",
                                holder.as_deref().unwrap_or("?"),
                                seconds / 3_600,
                                seconds / 60 % 60,
                                seconds % 60,
                                iso8601(since)
                            ),
                            format!(
                                "answer it (`sink {} item={number} epoch=<the claim's epoch> \
                                 answers={question} content=<the answer>`), or end the wait \
                                 by taking the item over or releasing it",
                                ledger.resource("note")
                            ),
                        )
                    }
                    "awaiting-closed" => (
                        format!(
                            "{short} is closed and still awaiting {}; a close answers a \
                             hand-back, so a write around the ledger did this",
                            rows[0]
                                .get("whom")
                                .map(|b| model::awaiting_name(&b.value).to_string())
                                .unwrap_or_else(|| "?".to_string())
                        ),
                        format!(
                            "reopen it (`sink {} item={number}`), which clears it, and close it \
                             again; or remove `ledger:awaiting` with one SPARQL UPDATE over `{}`",
                            ledger.resource("reopen"),
                            ledger.graph()
                        ),
                    ),
                    "priority-duplicate" => {
                        let mut values: Vec<i64> = rows
                            .iter()
                            .filter_map(|r| r.get("priority").and_then(|b| b.as_i64()))
                            .collect();
                        values.sort_unstable();
                        values.dedup();
                        let listed = values
                            .iter()
                            .map(i64::to_string)
                            .collect::<Vec<_>>()
                            .join(" and ");
                        (
                            format!(
                                "{short} holds {} priorities ({listed}); the ledger ranks it by \
                                 the most urgent, {}",
                                values.len(),
                                values.first().map_or("?".to_string(), i64::to_string)
                            ),
                            format!(
                                "set the priority again, which keeps one value \
                                 (`sink {} priority=<0 to 4>`)",
                                ledger.resource(&format!("item:{number}"))
                            ),
                        )
                    }
                    _ => (
                        format!(
                            "{short} holds {} states ({}); a transition is one compare-and-set, \
                             so a write around it did this",
                            states.len(),
                            states.join(", ")
                        ),
                        format!(
                            "keep one and remove the rest with one SPARQL UPDATE over `{}`",
                            ledger.graph()
                        ),
                    ),
                };
                problems.push(json::Problem {
                    check: check.to_string(),
                    item: json::item_ref(&ledger, number, &iri),
                    detail,
                    remedy,
                    holder,
                    states: if states.is_empty() {
                        vec![FILED.to_string()]
                    } else {
                        states
                    },
                    expires,
                });
            }
        }

        // ★ The close-condition checks (ledger #4825) run, and are named, only on a ledger that
        // holds a condition, so a ledger without one reads exactly as it did.
        let mut checked: Vec<&str> = CHECKS.iter().map(|(c, _)| *c).collect();
        if super::condition::any(&client).await? {
            problems.extend(super::condition::problems(&client, &self.kinds).await?);
            checked.extend(super::condition::CHECKS);
        }
        let repr = if want == JSON {
            json_repr(json::render(&json::DoctorDocument {
                schema: json::SCHEMA,
                ledger: ledger.name().to_string(),
                lifecycle: lifecycle.name().to_string(),
                checked_at: iso8601(now),
                checks: checked.iter().map(|c| c.to_string()).collect(),
                problems,
            })?)
        } else {
            let mut text = format!(
                "doctor: {} (lifecycle {}): {}\n",
                ledger.name(),
                lifecycle.name(),
                match problems.len() {
                    0 => "no problems".to_string(),
                    n => format!("{n} problem(s)"),
                }
            );
            for problem in &problems {
                text.push_str(&format!(
                    "\n  {:<14} {}\n  remedy for {} on {}: {}\n",
                    problem.check,
                    problem.detail,
                    problem.check,
                    problem.item.display.as_deref().unwrap_or(&problem.item.iri),
                    problem.remedy
                ));
            }
            text.push_str(&format!(
                "\nchecked: {} at {}\n",
                checked.join(", "),
                iso8601(now)
            ));
            plain(text)
        };

        // ★ Hung from THIS ledger's graph, not from every graph's: the answer says when it was
        // checked, so a recomputation shows, and one after a write to another ledger told
        // anyone who may read this one that the other had been written (ledger #1552).
        // ★ Cached under those write threads AND until the earliest running lease ends:
        // that moment adds a `lease-expired` problem with nothing written, and operational
        // time records no dependency (ledger #4762). Hand-backs also expire the cache when their wait
        // exceeds awaiting-age, even if no lease is running.
        let next = client
            .select(&fill(NEXT_EXPIRY, &client, lifecycle, now)?)
            .await?
            .first()
            .and_then(|row| row.get("next"))
            .and_then(|b| model::millis(&b.value));
        let next = next.into_iter().chain(awaiting_deadline).min();
        let repr = clock.until(repr, next);
        Ok(repr
            .depends_on(ikigai_store::UPDATE_THREAD)
            .depends_on(ikigai_store::LOAD_THREAD)
            .depends_on(ikigai_store::graph_thread(&client.ledger().graph())))
    }

    fn name(&self) -> &str {
        "ledger-doctor"
    }

    fn describe(&self) -> Description {
        read_scopes(
            Description::new("ledger-doctor")
                .title("What is structurally wrong with a ledger")
                .summary(
                    "Read-only, and it never repairs: every item with a machine's or an \
                     agent's claim and no in-flight state (orphaned), an in-flight state, no claim and no hand-back \
                     awaiting its dispatcher (abandoned), an expired lease, a state the \
                     ledger's lifecycle does not declare, two states, or a closed item still \
                     awaiting someone (awaiting-closed), or an open hand-back waiting longer than \
                     awaiting-age (awaiting-stale), or a question waiting for an answer longer \
                     than question-age (question-stale; an item awaiting a person is never \
                     lease-expired) — all at once, each with a remedy. Each \
                     check is a stored SPARQL query over the ledger's graph.",
                )
                .verb(Verb::Source)
                .verb(Verb::Meta)
                .input(ledger_arg("doctor"))
                .input(ArgSpec::new("awaiting-age")
                    .default_value("24h")
                    .class(v::ext::XSD_STRING)
                    .summary("Report hand-backs waiting strictly longer than this duration: 30m, 24h, 3d or PT24H. Default 24h; positive, at most 366d. Legacy newest Evidence: comments are reported as inferred hand-backs."))
                .input(ArgSpec::new("question-age")
                    .default_value("24h")
                    .class(v::ext::XSD_STRING)
                    .summary("Report questions waiting for an answer strictly longer than this duration, by the question's age: 30m, 24h, 3d or PT24H. Default 24h; positive, at most 366d (ledger #5263)."))
                .input(as_arg(&STATE_FACES))
                .output(PLAIN)
                .output(JSON),
        )
    }
}
