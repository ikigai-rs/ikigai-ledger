//! **The revisit-date migration** (ledger #4916, "Upgrade from older versions" in
//! `docs/design/deferred-revisit.md`): copy each open deferred item's `## Check by: YYYY-MM-DD`
//! date into `ledger:revisitBy`, through the defer Sink, and report every item it did not.
//!
//! ★ **It is rerunnable and idempotent, and it never edits a body.** The date is written with
//! `if_revisit_by=none`, a compare-and-set that is a clause of the write itself, so it never
//! overwrites a different existing date; a rerun finds each date already agreeing and writes
//! nothing. An item with no date line, a malformed one, two (even identical ones), or a stored
//! date that differs gets no automatic date and a row in the exception report. The body stays
//! the record, and `Revisit when` stays prose.

use ikigai_core::{ArgRef, Capability, Error, Iri, Kernel, Request, Verb};

use crate::vocabulary as v;

/// What the migration found in one body's `Check by` lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyDate {
    /// No `Check by` line.
    None,
    /// Exactly one line, and a valid calendar date.
    One(String),
    /// A `Check by` line whose date is missing, misshapen or not a calendar date. The line.
    Malformed(String),
    /// Two or more `Check by` lines, even identical ones.
    Several(usize),
}

/// Read a body's `Check by` lines as the hub script's regex does
/// (`^#*\s*Check by:\s*(\d{4}-\d{2}-\d{2})`), but detecting a line that starts the same way and
/// does not match, so a malformed one is never silently missed.
pub fn scan_body(body: &str) -> BodyDate {
    let mut lines = Vec::new();
    for line in body.lines() {
        let rest = line.trim_start_matches('#').trim_start();
        if let Some(after) = rest.strip_prefix("Check by:") {
            lines.push((line.trim(), after.trim_start()));
        }
    }
    match lines.as_slice() {
        [] => BodyDate::None,
        [(line, after)] => {
            let candidate: String = after.chars().take(10).collect();
            if shaped(&candidate) && real_date(&candidate) {
                BodyDate::One(candidate)
            } else {
                BodyDate::Malformed((*line).to_string())
            }
        }
        many => BodyDate::Several(many.len()),
    }
}

fn shaped(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

fn real_date(text: &str) -> bool {
    let number = |range: std::ops::Range<usize>| text[range].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day >= 1 && day <= days
}

/// What became of one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The date was written.
    Set(String),
    /// The item already held exactly this date: nothing was written.
    Agrees(String),
    /// No automatic date, and why: a row of the exception report.
    Exception(String),
}

/// One item's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The item's IRI.
    pub item: String,
    /// What happened.
    pub outcome: Outcome,
}

/// The whole run, in item order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// One row per open deferred item.
    pub rows: Vec<Row>,
}

impl Report {
    /// The plain text report: a count line in words, then one line per item.
    pub fn plain(&self) -> String {
        let count = |f: fn(&Outcome) -> bool| self.rows.iter().filter(|r| f(&r.outcome)).count();
        let mut out = format!(
            "{} open deferred item(s): {} set, {} already agreed, {} for review\n",
            self.rows.len(),
            count(|o| matches!(o, Outcome::Set(_))),
            count(|o| matches!(o, Outcome::Agrees(_))),
            count(|o| matches!(o, Outcome::Exception(_))),
        );
        for row in &self.rows {
            match &row.outcome {
                Outcome::Set(date) => out.push_str(&format!("{}: set {date}\n", row.item)),
                Outcome::Agrees(date) => {
                    out.push_str(&format!("{}: already agrees, {date}\n", row.item))
                }
                Outcome::Exception(why) => out.push_str(&format!("{}: {why}\n", row.item)),
            }
        }
        out
    }

    /// The rows that need a person.
    pub fn exceptions(&self) -> impl Iterator<Item = &Row> {
        self.rows
            .iter()
            .filter(|row| matches!(row.outcome, Outcome::Exception(_)))
    }
}

fn arg(request: Request, name: &str, value: &str) -> Request {
    request.with_arg(name, ArgRef::Inline(value.as_bytes().to_vec()))
}

/// Run the migration over every OPEN deferred item of `ledger` (not only those labeled
/// `deferred`), under `capability`, which needs the ledger's `read:` and `write:` grants and the
/// store's graph grants for it. Safe to run again.
pub async fn migrate(
    kernel: &Kernel,
    capability: &Capability,
    ledger: &str,
) -> Result<Report, Error> {
    let graph = crate::Ledger::parse(ledger)?.graph();
    let query = format!(
        "SELECT ?item ?body (GROUP_CONCAT(STR(?date); separator=\"|\") AS ?dates) WHERE {{ \
         GRAPH <{graph}> {{ ?item <{status}> <{open}> ; <{deferred}> true . \
         OPTIONAL {{ ?item <{body}> ?body }} OPTIONAL {{ ?item <{by}> ?date }} }} }} \
         GROUP BY ?item ?body ORDER BY ?item",
        status = v::STATUS,
        open = v::OPEN,
        deferred = v::DEFERRED,
        body = v::BODY,
        by = v::REVISIT_BY,
    );
    let rows = select(kernel, capability, &query).await?;
    let mut report = Report::default();
    for row in rows {
        let item = row.get("item").cloned().unwrap_or_default();
        let body = row.get("body").cloned().unwrap_or_default();
        let stored: Vec<String> = row
            .get("dates")
            .map(|d| {
                d.split('|')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let held = if stored.is_empty() {
            "no date stored".to_string()
        } else {
            format!("stored {}", stored.join(", "))
        };
        let outcome = match scan_body(&body) {
            BodyDate::None => {
                Outcome::Exception(format!("no date: the body has no Check by line ({held})"))
            }
            BodyDate::Malformed(line) => Outcome::Exception(format!(
                "malformed: `{line}` is not a Check by date ({held})"
            )),
            BodyDate::Several(n) => Outcome::Exception(format!(
                "two dates: the body has {n} Check by lines ({held})"
            )),
            BodyDate::One(date) if stored == [date.clone()] => Outcome::Agrees(date),
            BodyDate::One(date) => {
                let request = arg(
                    arg(
                        arg(
                            Request::new(
                                Verb::Sink,
                                Iri::parse("urn:iki:ledger:defer").expect("a constant IRI"),
                            ),
                            "item",
                            &item,
                        ),
                        "revisit_by",
                        &date,
                    ),
                    "if_revisit_by",
                    "none",
                );
                match kernel.issue(request, capability).await {
                    Ok(_) => Outcome::Set(date),
                    // The Sink's answer is the authority: a different stored date is never
                    // overwritten, and never retried with another expectation.
                    Err(Error::Conflict(_)) => {
                        let now = stored_dates(kernel, capability, &graph, &item).await?;
                        if now == [date.clone()] {
                            Outcome::Agrees(date)
                        } else {
                            Outcome::Exception(format!(
                                "conflict: stored {}, body {date}",
                                if now.is_empty() {
                                    "none".to_string()
                                } else {
                                    now.join(", ")
                                }
                            ))
                        }
                    }
                    Err(other) => return Err(other),
                }
            }
        };
        report.rows.push(Row { item, outcome });
    }
    Ok(report)
}

async fn stored_dates(
    kernel: &Kernel,
    capability: &Capability,
    graph: &str,
    item: &str,
) -> Result<Vec<String>, Error> {
    let query = format!(
        "SELECT ?date WHERE {{ GRAPH <{graph}> {{ <{item}> <{}> ?date }} }} ORDER BY ?date",
        v::REVISIT_BY
    );
    Ok(select(kernel, capability, &query)
        .await?
        .into_iter()
        .filter_map(|row| row.get("date").cloned())
        .collect())
}

async fn select(
    kernel: &Kernel,
    capability: &Capability,
    query: &str,
) -> Result<Vec<std::collections::BTreeMap<String, String>>, Error> {
    let request = arg(
        Request::new(
            Verb::Source,
            Iri::parse("urn:iki:store:select").expect("a constant IRI"),
        ),
        "query",
        query,
    );
    let answer = kernel.issue(request, capability).await?;
    let doc: serde_json::Value = serde_json::from_slice(&answer.bytes)
        .map_err(|e| Error::Endpoint(format!("the store's answer was not JSON: {e}")))?;
    let bindings = doc["results"]["bindings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    Ok(bindings
        .iter()
        .map(|binding| {
            binding
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| Some((k.clone(), v["value"].as_str()?.to_string())))
                .collect()
        })
        .collect())
}
