//! Compatibility of `next` with its pre-exclusion-mode faces.
mod common;
use common::*;
use ikigai_core::{Clock, Fallback, Kernel, Space, Time};
use std::sync::Arc;
struct Fixed;
impl Clock for Fixed {
    fn now(&self) -> Time {
        Time::from_millis(1_789_430_400_000)
    }
}
fn fixture() -> Kernel {
    let store = ikigai_store::DurableStore::in_memory().unwrap();
    let space = Fallback::new(vec![
        Arc::new(ikigai_store::space(store)) as Arc<dyn Space>,
        Arc::new(ikigai_ledger::space()),
    ]);
    let kernel =
        Kernel::with_meta_renderer(Arc::new(space), Arc::new(ikigai_vocab::TurtleRenderer))
            .with_clock(Arc::new(Fixed));
    let content = r#"PREFIX l: <https://ikigai-rs.dev/ns/ledger#>
      PREFIX d: <http://purl.org/dc/terms/>
      INSERT DATA { GRAPH <urn:iki:ledger:graph:default> {
      <urn:iki:ledger:default:item:fixed1> a l:Item; l:number 1; d:title "Blocker"; d:created "2026-09-15T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>; d:modified "2026-09-15T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>; l:status l:open; l:blocks <urn:iki:ledger:default:item:fixed2> .
      <urn:iki:ledger:default:item:fixed2> a l:Item; l:number 2; d:title "Blocked"; d:created "2026-09-15T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>; d:modified "2026-09-15T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>; l:status l:open .
      <urn:iki:ledger:default:item:fixed3> a l:Item; l:number 3; d:title "Held"; d:created "2026-09-15T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>; d:modified "2026-09-15T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>; l:status l:open; l:claimedBy "worker" .
      <urn:iki:ledger:default:item:fixed4> a l:Item; l:number 4; d:title "Deferred"; d:created "2026-09-15T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>; d:modified "2026-09-15T00:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>; l:status l:open; l:deferred true .
      } }"#;
    sink(
        &kernel,
        "urn:iki:store:graph-update",
        &[
            ("graph", "urn:iki:ledger:graph:default"),
            ("content", content),
        ],
    );
    kernel
}
#[test]
fn default_and_all_match_main() {
    let kernel = fixture();
    // Captured from origin/main (before ledger #5039) with this fixture and fixed clock.
    // Only the additive JSON and Turtle digest fields were added for ledger #5187.
    for (face, expected) in [
        ("text/plain", include_str!("fixtures/next-main-plain")),
        ("application/json", include_str!("fixtures/next-main-json")),
        ("text/turtle", include_str!("fixtures/next-main-turtle")),
    ] {
        let actual = source(&kernel, "urn:iki:ledger:next", &[("as", face)]);
        assert_eq!(actual, expected, "default {face}");
        assert_eq!(
            source(
                &kernel,
                "urn:iki:ledger:next",
                &[("as", face), ("excluded", "all")]
            ),
            expected,
            "all {face}"
        );
    }
}
