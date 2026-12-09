# Rename a ledger, $FROM to $TO (ledger #4825). Run it on the OLD release, against a backup,
# through urn:iki:store:update under root, before upgrading to a release that reserves $FROM.
#
# Every IRI a ledger writes embeds its name, so a rename is a rewrite, not a graph move: each
# subject and object under urn:iki:ledger:$FROM: (items, comments, events, aliases, the counter,
# mirrors) moves to urn:iki:ledger:$TO:, in every graph, and the ledger's three graphs
# (urn:iki:ledger:graph:$FROM, its :deleted graveyard and its :session summaries) move to the
# new name. Literals are not rewritten: a display number kept in a literal (`$FROM#12`) stays.
DELETE { GRAPH ?g { ?s ?p ?o } }
INSERT { GRAPH ?g2 { ?s2 ?p ?o2 } }
WHERE {
  GRAPH ?g { ?s ?p ?o }
  BIND("urn:iki:ledger:$FROM:" AS ?old)
  BIND("urn:iki:ledger:$TO:" AS ?new)
  BIND("urn:iki:ledger:graph:$FROM" AS ?oldGraph)
  BIND("urn:iki:ledger:graph:$TO" AS ?newGraph)
  BIND(IF(STR(?g) = ?oldGraph || STRSTARTS(STR(?g), CONCAT(?oldGraph, ":")),
          IRI(CONCAT(?newGraph, STRAFTER(STR(?g), ?oldGraph))), ?g) AS ?g2)
  BIND(IF(isIRI(?s) && STRSTARTS(STR(?s), ?old),
          IRI(CONCAT(?new, STRAFTER(STR(?s), ?old))),
          IF(isIRI(?s) && (STR(?s) = ?oldGraph || STRSTARTS(STR(?s), CONCAT(?oldGraph, ":"))),
             IRI(CONCAT(?newGraph, STRAFTER(STR(?s), ?oldGraph))), ?s)) AS ?s2)
  BIND(IF(isIRI(?o) && STRSTARTS(STR(?o), ?old),
          IRI(CONCAT(?new, STRAFTER(STR(?o), ?old))),
          IF(isIRI(?o) && (STR(?o) = ?oldGraph || STRSTARTS(STR(?o), CONCAT(?oldGraph, ":"))),
             IRI(CONCAT(?newGraph, STRAFTER(STR(?o), ?oldGraph))), ?o)) AS ?o2)
  FILTER(!sameTerm(?g2, ?g) || !sameTerm(?s2, ?s) || !sameTerm(?o2, ?o))
} ;
# An emptied graph keeps its name in the store, so the old ones are dropped.
DROP SILENT GRAPH <urn:iki:ledger:graph:$FROM> ;
DROP SILENT GRAPH <urn:iki:ledger:graph:$FROM:deleted> ;
DROP SILENT GRAPH <urn:iki:ledger:graph:$FROM:session>
