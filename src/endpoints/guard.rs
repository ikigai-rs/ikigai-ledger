//! Item write preconditions (ledger #5187). Only the first operation reads the
//! replaceable fields. Later operations see earlier replacements in the same update.

use super::*;

pub(super) fn argument() -> ArgSpec {
    ArgSpec::new("if_digest")
        .summary("Write only if the item still holds this digest from its JSON or Turtle face.")
        .class(v::ext::XSD_STRING)
        .optional()
}

pub(super) fn declared(inv: &Invocation<'_>, description: Description) -> Result<()> {
    let action = description
        .actions
        .iter()
        .find(|a| a.verb == inv.request.verb)
        .expect("guarded writes have explicit actions");
    for (name, value) in &inv.request.args {
        // The command line sends empty inline content even for a bare Delete.
        if inv.request.verb == Verb::Delete
            && name == "content"
            && matches!(value, ikigai_core::ArgRef::Inline(bytes) if bytes.is_empty())
        {
            continue;
        }
        if !matches!(
            name.as_str(),
            "content-type" | "received" | "client" | "principal"
        ) && !action.inputs.iter().any(|input| input.name == *name)
        {
            return Err(Error::InvalidArgument {
                name: name.clone(),
                detail: "this write accepts only the inputs listed by Meta and the transport arguments content-type, received, client and principal, so remove this argument and try again".into(),
            });
        }
    }
    Ok(())
}

pub(super) struct Guard {
    expected: Option<String>,
    pub(super) json: bool,
}

impl Guard {
    pub(super) fn read(inv: &Invocation<'_>) -> Result<Self> {
        let expected = inv.optional_str("if_digest")?;
        if let Some(value) = expected {
            if !value
                .strip_prefix("sha256:")
                .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(Error::InvalidArgument {
                    name: "if_digest".into(),
                    detail: "send the item's digest as sha256: followed by 64 hexadecimal digits"
                        .into(),
                });
            }
        }
        Ok(Self {
            expected: expected.map(str::to_ascii_lowercase),
            json: wanted_face(inv, &WRITE_FACES)? == JSON,
        })
    }

    pub(super) fn active(&self) -> bool {
        self.expected.is_some()
    }

    pub(super) fn matches(&self, item: &Item) -> bool {
        self.expected.is_none() || self.expected == item.digest
    }

    /// Each binding must be unique, including when a second value arrives
    /// after the read. Otherwise one matching row could authorize the write.
    pub(super) fn clause(&self, item: &str) -> String {
        let Some(expected) = &self.expected else {
            return String::new();
        };
        let mut pattern = String::new();
        let mut frame = literal(model::DIGEST_VERSION);
        for (field, predicate) in model::DIGEST_FIELDS {
            let var = format!("?digest_{field}");
            let triple = format!("<{item}> <{predicate}> {var} .");
            if matches!(field, "title" | "status") {
                pattern.push_str(&triple);
            } else {
                pattern.push_str(&format!(" OPTIONAL {{ {triple} }} "));
            }
            pattern.push_str(&format!(
                " FILTER NOT EXISTS {{ <{item}> <{predicate}> ?other_{field} FILTER(!sameTerm(?other_{field}, {var})) }} "
            ));
            let value = format!("COALESCE(STR({var}), \"\")");
            frame.push_str(&format!(", STR(STRLEN({value})), \":\", {value}"));
        }
        format!(
            "{pattern} FILTER(SHA256(CONCAT({frame})) = {})",
            literal(&expected[7..])
        )
    }

    pub(super) fn answer(
        &self,
        client: &StoreClient<'_, '_>,
        item: &Item,
        outcome: &str,
        text: String,
    ) -> Result<Representation> {
        if !self.json {
            return Ok(plain(text));
        }
        let ledger = client.ledger();
        let answer = json::answer(
            ledger,
            outcome,
            json::item_ref(ledger, item.number, &item.iri),
        );
        Ok(json_repr(json::render(&answer)?))
    }

    /// Diagnose a miss in priority order, from a fresh read. A change back to
    /// the expected state after a miss does not authorize an automatic retry.
    pub(super) async fn miss(
        &self,
        client: &StoreClient<'_, '_>,
        iri: &str,
        verb: &str,
        epoch: Option<u64>,
        condition: Option<&condition::Checking>,
    ) -> Result<Error> {
        let item = require_item(client, iri).await?;
        let mut failures = Vec::new();
        if let Err(Error::Conflict(message)) = check_fence(&item, epoch) {
            failures.push(message);
        }
        if let Some(kinds) = condition.filter(|_| item.open) {
            if let Some(error) = condition::refusal_now(client, &item, kinds).await? {
                match error {
                    Error::Conflict(message) if failures.is_empty() && self.matches(&item) => {
                        failures.push(message)
                    }
                    Error::Conflict(_) => failures.push(format!(
                        "{} did not pass its close condition (read {} for details)",
                        item.short(),
                        condition::resource_iri(client.ledger(), &item)
                    )),
                    other => return Ok(other),
                }
            }
        }
        let short = item.short();
        if let Some(expected) = &self.expected {
            if !self.matches(&item) {
                let held = match &item.digest {
                    Some(value) => format!("holds {value}"),
                    None => "has multiple values for a digest field, so correct those values before retrying".into()
                };
                let mut last = String::new();
                if let Some(event) = history::read(client, iri)
                    .await?
                    .into_iter()
                    .rev()
                    .find(|e| {
                        !e.imported
                            && matches!(e.kind.as_str(), "edit" | "close" | "closed" | "reopened")
                    })
                {
                    if let Some(at) = event.committed.or(event.at) {
                        last.push_str(&format!(" at {at}"));
                    }
                    if let Some(who) = event.committer.or(event.author) {
                        last.push_str(&format!(" by {who}"));
                    }
                    if !last.is_empty() {
                        last.insert_str(0, ", last changed");
                    }
                }
                failures.push(format!("{short} was not {verb} because the write expected digest {expected} and {short} {held}{last}, so nothing was written — read {short} again and retry with its new digest if the change is still wanted."));
            }
        }
        if failures.is_empty() {
            failures.push(format!("{short} was not {verb} because it changed during the write, so read it again before retrying."));
        }
        let message = failures.join(", and ");
        // Core carries Conflict as a string. Preserve the failure class and put
        // the JSON refusal in that payload for callers requesting the JSON face.
        Ok(Error::Conflict(if self.json && self.active() {
            serde_json::json!({"schema":json::SCHEMA,"message":message,"expected":self.expected,"held":item.digest}).to_string()
        } else {
            message
        }))
    }
}

pub(super) async fn recorded(client: &StoreClient<'_, '_>, event: &str) -> Result<bool> {
    client
        .ask(&format!(
            "ASK {{ {} }}",
            client.in_graph(&format!("<{event}> <{}> ?any", v::ext::TYPE))
        ))
        .await
}
