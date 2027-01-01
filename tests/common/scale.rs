//! Scale a default ledger filed through the Sinks by copying its graph.
use crate::common::{select, sink};
use ikigai_core::Kernel;
use ikigai_ledger::vocabulary as v;
use serde_json::Value;

const GRAPH: &str = "urn:iki:ledger:graph:default";
const COUNTER: &str = "urn:iki:ledger:default:counter";
const ITEM_PREFIX: &str = "urn:iki:ledger:default:";

// ------------------------------------------------------------------- copying it

/// One term of the 1x ledger, as a copy must rewrite it.
enum Term {
    Iri(String),
    /// A `ledger:number`, shifted per copy.
    Number(i64),
    /// Any other literal, already in N-Triples form.
    Literal(String),
    Blank(String),
}

pub struct Quad {
    s: Term,
    p: String,
    o: Term,
}

pub fn dump(kernel: &Kernel) -> Vec<Quad> {
    let json: Value = serde_json::from_str(&select(
        kernel,
        &format!("SELECT ?s ?p ?o WHERE {{ GRAPH <{GRAPH}> {{ ?s ?p ?o }} }}"),
    ))
    .expect("the store answers JSON");
    let term = |b: &Value, number: bool| -> Term {
        let value = b["value"].as_str().expect("a value").to_string();
        match b["type"].as_str() {
            Some("uri") => Term::Iri(value),
            Some("bnode") => Term::Blank(value),
            _ if number => Term::Number(value.parse().expect("an integer number")),
            _ => {
                let lexical = value
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', "\\n")
                    .replace('\r', "\\r");
                Term::Literal(match (b["datatype"].as_str(), b["xml:lang"].as_str()) {
                    (_, Some(lang)) => format!("\"{lexical}\"@{lang}"),
                    (Some(dt), _) => format!("\"{lexical}\"^^<{dt}>"),
                    _ => format!("\"{lexical}\""),
                })
            }
        }
    };
    json["results"]["bindings"]
        .as_array()
        .expect("bindings")
        .iter()
        .map(|row| {
            let p = row["p"]["value"].as_str().expect("a predicate").to_string();
            let s = term(&row["s"], false);
            let number = p == v::NUMBER && !matches!(&s, Term::Iri(s) if s == COUNTER);
            Quad {
                o: term(&row["o"], number),
                s,
                p,
            }
        })
        .collect()
}

/// Copy `c`'s spelling of a minted IRI: every 23-character id segment gets a first two
/// characters no minted id has this century (`z?`), so copies never collide.
fn rewrite(iri: &str, copy: usize) -> String {
    if copy == 0
        || !iri.starts_with(ITEM_PREFIX)
        || iri == COUNTER
        || iri == "urn:iki:ledger:default:transition"
    {
        return iri.to_string();
    }
    // Transition subjects are keyed by sequence, without a minted id.
    if let Some(seq) = iri.strip_prefix("urn:iki:ledger:default:transition:seq:") {
        return format!("{ITEM_PREFIX}transition:copy:{copy}:seq:{seq}");
    }
    const CROCKFORD: &[u8] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let code = format!(
        "{}{}",
        CROCKFORD[31 - copy / 32] as char,
        CROCKFORD[copy % 32] as char
    );
    let out = iri
        .split(':')
        .map(|segment| {
            if segment.len() == 23 {
                format!("{code}{}", &segment[2..])
            } else {
                segment.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(":");
    assert_ne!(out, iri, "an IRI with no minted id: {iri}");
    out
}

fn render(term: &Term, copy: usize, shift: i64) -> String {
    match term {
        Term::Iri(iri) => format!("<{}>", rewrite(iri, copy)),
        Term::Number(n) => (n + shift * copy as i64).to_string(),
        Term::Literal(literal) => literal.clone(),
        Term::Blank(id) => format!("_:c{copy}x{id}"),
    }
}

/// `scale` copies of the 1x ledger into `kernel`'s store, in updates under its 1 MiB bound.
pub fn load(kernel: &Kernel, quads: &[Quad], items: usize, scale: usize) {
    let shift = items as i64;
    let update = |data: &str| {
        sink(
            kernel,
            "urn:iki:store:graph-update",
            &[
                ("graph", GRAPH),
                (
                    "content",
                    &format!("INSERT DATA {{ GRAPH <{GRAPH}> {{ {data} }} }}"),
                ),
            ],
        );
    };
    let mut data = String::new();
    for copy in 0..scale {
        for quad in quads {
            if copy > 0 && matches!(&quad.s, Term::Iri(s) if s == COUNTER) {
                continue;
            }
            data.push_str(&format!(
                "{} <{}> {} .\n",
                render(&quad.s, copy, shift),
                quad.p,
                render(&quad.o, copy, shift)
            ));
            if data.len() > 600 * 1024 {
                update(&data);
                data.clear();
            }
        }
    }
    if !data.is_empty() {
        update(&data);
    }
    update_counter(kernel, v::LAST_NUMBER, (items * scale) as i64);
}

fn update_counter(kernel: &Kernel, last: &str, to: i64) {
    sink(
        kernel,
        "urn:iki:store:graph-update",
        &[
            ("graph", GRAPH),
            (
                "content",
                &format!(
                    "DELETE {{ GRAPH <{GRAPH}> {{ <{COUNTER}> <{last}> ?n }} }} \
                     INSERT {{ GRAPH <{GRAPH}> {{ <{COUNTER}> <{last}> {to} }} }} \
                     WHERE {{ GRAPH <{GRAPH}> {{ <{COUNTER}> <{last}> ?n }} }}"
                ),
            ),
        ],
    );
}
