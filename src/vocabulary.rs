//! The terms this module writes.
//!
//! The *graphs* they are written in are not here: a ledger's graph, graveyard, counter
//! and subject IRIs all carry its name and are derived from it — see [`crate::ledger`].
//!
//! The vocabulary is embedded from [`vocabulary.ttl`](https://github.com/ikigai-rs/ikigai-ledger/blob/main/src/vocabulary.ttl)
//! so the table and its documentation cannot drift apart — there is only one artifact,
//! and the constants below are checked against it by
//! `every_term_this_module_writes_is_defined_in_the_vocabulary`.
//!
//! Unlike `ikigai-log`, nothing here is *driven* by the graph at runtime: the ledger's
//! terms are a fixed domain model, not an extensible table, so parsing the Turtle on
//! every call would buy nothing. It is embedded for the test, for the `/ns` publication
//! that a second consumer would trigger, and because a vocabulary that lives only in
//! string constants has no comments.

/// The namespace this crate owns. Self-contained — the `sig:`/`log:` precedent — so no
/// arc here blocks on a manual `ikigai-rs.dev/ns` deploy.
pub const LEDGER_NS: &str = "https://ikigai-rs.dev/ns/ledger#";

/// The vocabulary source, embedded.
pub const VOCABULARY_TTL: &str = include_str!("vocabulary.ttl");

/// IRI prefixes for the skolemized nodes this module mints that belong to NO ledger.
/// Every emitted node has a stable IRI; nothing here is ever a blank node.
///
/// A ledger's own subjects — items, comments, tombstones, its counter and its selections
/// — are minted by [`Ledger`](crate::Ledger), because they carry its name.
pub mod iri {
    /// `urn:iki:ledger:policy:{name}` — a property of the host's configuration rather
    /// than of any one ledger, which is why it has no ledger segment.
    pub const POLICY: &str = "urn:iki:ledger:policy:";
    /// `urn:iki:ledger:lifecycle:{name}` — host configuration like a policy, and every state
    /// of one is `{that}:{state}`. See [`crate::lifecycle`].
    pub const LIFECYCLE: &str = crate::lifecycle::PREFIX;
    /// `urn:iki:ledger:awaiting:dispatcher` — one of the two values `ledger:awaiting` takes
    /// (the other is [`AWAITING_PERSON`], since 0.28.2): the item
    /// was handed back (`comment handback=true`) and waits for whoever dispatched it to check
    /// the evidence and close it. An IRI rather than a boolean so a later "awaiting whom" is
    /// additive (ledger #1199).
    pub const AWAITING_DISPATCHER: &str = "urn:iki:ledger:awaiting:dispatcher";
    /// `urn:iki:ledger:awaiting:person` — the item's holder asked a question
    /// (`comment asks=true`) and waits, still holding its claim, for a person to answer it
    /// (ledger #5261).
    pub const AWAITING_PERSON: &str = "urn:iki:ledger:awaiting:person";
}

/// External terms, reused rather than reinvented.
pub mod ext {
    /// `dcterms:title`
    pub const TITLE: &str = "http://purl.org/dc/terms/title";
    /// `dcterms:created`
    pub const CREATED: &str = "http://purl.org/dc/terms/created";
    /// `dcterms:modified`
    pub const MODIFIED: &str = "http://purl.org/dc/terms/modified";
    /// `rdf:type`
    pub const TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
    /// `rdfs:label`
    pub const LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
    /// `rdfs:comment`
    pub const COMMENT: &str = "http://www.w3.org/2000/01/rdf-schema#comment";
    /// `owl:versionInfo`
    pub const VERSION_INFO: &str = "http://www.w3.org/2002/07/owl#versionInfo";
    /// `prov:generatedAtTime`
    pub const GENERATED_AT: &str = "http://www.w3.org/ns/prov#generatedAtTime";
    /// `prov:invalidatedAtTime`
    pub const INVALIDATED_AT: &str = "http://www.w3.org/ns/prov#invalidatedAtTime";
    /// `prov:actedOnBehalfOf` — read, never written: the enrollment in a host's participants
    /// graph that lets a committer claim another principal as an author (ledger #2827).
    pub const ACTED_ON_BEHALF_OF: &str = "http://www.w3.org/ns/prov#actedOnBehalfOf";
    /// `sig:contentHash` — ikigai-sign's term, and the tagged-digest convention with it,
    /// so a tombstone's hash joins with a signature graph instead of colliding with one.
    /// Named rather than depended on: one `&str` does not justify pulling
    /// ed25519-dalek, p256 and base64 into this crate.
    pub const CONTENT_HASH: &str = "https://ikigai-rs.dev/ns/sign#contentHash";
    /// The namespace of the term above, for the conformance walk's registration.
    pub const SIGN_NS: &str = "https://ikigai-rs.dev/ns/sign#";
    /// `xsd:dateTime`
    pub const XSD_DATETIME: &str = "http://www.w3.org/2001/XMLSchema#dateTime";
    /// `xsd:integer`
    pub const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";
    /// `xsd:duration`
    pub const XSD_DURATION: &str = "http://www.w3.org/2001/XMLSchema#duration";
    /// `xsd:dayTimeDuration` — a waiter's poll, which an offer's end is computed from.
    pub const XSD_DAY_TIME_DURATION: &str = "http://www.w3.org/2001/XMLSchema#dayTimeDuration";
    /// `xsd:boolean`
    pub const XSD_BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";
    /// `xsd:date`
    pub const XSD_DATE: &str = "http://www.w3.org/2001/XMLSchema#date";
    /// `xsd:string`
    pub const XSD_STRING: &str = "http://www.w3.org/2001/XMLSchema#string";
    /// `xsd:anyURI`
    pub const XSD_ANY_URI: &str = "http://www.w3.org/2001/XMLSchema#anyURI";
}

/// One `ledger:` term, as a full IRI.
macro_rules! term {
    ($(#[$doc:meta] $name:ident => $local:literal;)*) => {
        $(
            #[$doc]
            pub const $name: &str = concat!("https://ikigai-rs.dev/ns/ledger#", $local);
        )*
        /// Every `ledger:` term this module can write — the list the vocabulary test
        /// holds `vocabulary.ttl` to, so a term added in code and forgotten in the
        /// graph fails a test rather than shipping as an undefined predicate.
        pub const ALL: &[&str] = &[$($name),*];
    };
}

term! {
    /// `ledger:eventSequence`
    EVENT_SEQUENCE => "eventSequence";
    /// `ledger:itemRevision` — an item's durable commit order, allocated in the recording update (ledger #4199).
    ITEM_REVISION => "itemRevision";
    /// `ledger:Transition` — one entry of a ledger's transition feed (ledger #4116).
    TRANSITION_CLASS => "Transition";
    /// `ledger:transitionSeq` — an entry's place in its ledger's transition feed, from 1.
    TRANSITION_SEQ => "transitionSeq";
    /// `ledger:transitionHead` — on the feed, the last sequence number allocated.
    TRANSITION_HEAD => "transitionHead";
    /// `ledger:transitionKind` — filed, claimed, released, handed back, lapsed, closed, reopened, asked or answered.
    TRANSITION_KIND => "transitionKind";
    /// `ledger:transitionEvent` — the node whose write the entry records.
    TRANSITION_EVENT => "transitionEvent";
    /// `ledger:transitionItem` — the item an entry's transition happened to; not `ledger:onItem`, as an entry is not one of the item's records.
    TRANSITION_ITEM => "transitionItem";
    /// `ledger:transitionEpoch` — on an entry, the item's claim epoch when the transition was written.
    TRANSITION_EPOCH => "transitionEpoch";
    /// `ledger:transitionPrincipal` — on an entry, the principal the door minted for the write.
    TRANSITION_PRINCIPAL => "transitionPrincipal";
    /// `ledger:transitionFeedEpoch` — on the feed, its incarnation, minted with its first entry.
    TRANSITION_FEED_EPOCH => "transitionFeedEpoch";
    /// `ledger:closedAt`
    CLOSED_AT => "closedAt";
    /// `ledger:closedAtSource`
    CLOSED_AT_SOURCE => "closedAtSource";
    /// `ledger:StatusEvent`
    STATUS_EVENT_CLASS => "StatusEvent";
    /// `ledger:evidence` — what closed an item, on that close's status event (ledger #2842).
    EVIDENCE => "evidence";
    /// `ledger:ClaimEvent` — a first claim or a takeover, as it was taken (ledger #2819).
    CLAIM_EVENT_CLASS => "ClaimEvent";
    /// `ledger:claimedEarly` — the claimant chose to bypass the ready condition.
    CLAIMED_EARLY => "claimedEarly";
    /// `ledger:ReleaseEvent` — a claim released, by whom and why (ledger #2819).
    RELEASE_EVENT_CLASS => "ReleaseEvent";
    /// `ledger:EditEvent` — an edit that creates no node, and who made it (ledger #2819).
    EDIT_EVENT_CLASS => "EditEvent";
    /// `ledger:EarlierText` — an item's title and body just before one edit (ledger #5754).
    EARLIER_TEXT_CLASS => "EarlierText";
    /// `ledger:earlierTitle` — on a `ledger:EarlierText`, the title the edit replaced.
    EARLIER_TITLE => "earlierTitle";
    /// `ledger:earlierBody` — on a `ledger:EarlierText`, the body the edit replaced.
    EARLIER_BODY => "earlierBody";
    /// `ledger:replacedBy` — on a `ledger:EarlierText`, the edit event that replaced it.
    REPLACED_BY => "replacedBy";
    /// `ledger:erasedAt` — on a `ledger:EarlierText`, when its text was erased.
    ERASED_AT => "erasedAt";
    /// `ledger:erasedBy` — on a `ledger:EarlierText`, who erased its text.
    ERASED_BY => "erasedBy";
    /// `ledger:LapseEvent` — a lease ran out on an open item not handed back (ledger #3709).
    LAPSE_EVENT_CLASS => "LapseEvent";
    /// `ledger:lapsedAt` — on a lapse event, when the lapsed lease ran out.
    LAPSED_AT => "lapsedAt";
    /// `ledger:lapsedEpoch` — on a lapse event, the epoch of the claim whose lease ran out.
    LAPSED_EPOCH => "lapsedEpoch";
    /// `ledger:takeoverFrom` — the holder label a takeover took the claim from.
    TAKEOVER_FROM => "takeoverFrom";
    /// `ledger:releaseReason` — `released`, `closed` or `takeover`.
    RELEASE_REASON => "releaseReason";
    /// `ledger:handedBackBy` — the holder label on a hand-back comment.
    HANDED_BACK_BY => "handedBackBy";
    /// `ledger:handBack` — marks a comment as a hand-back (ledger #3071).
    HAND_BACK => "handBack";
    /// `ledger:question` — marks a comment as a question its holder asked (ledger #5261).
    QUESTION => "question";
    /// `ledger:questionEpoch` — on a question, the claim epoch it was asked at.
    QUESTION_EPOCH => "questionEpoch";
    /// `ledger:questionHolder` — on a question, the holder label of the claim that asked it.
    QUESTION_HOLDER => "questionHolder";
    /// `ledger:questionChoice` — reserved for a question's choices; not written yet.
    QUESTION_CHOICE => "questionChoice";
    /// `ledger:answers` — on a dispatch note, the question it answers (ledger #5262).
    ANSWERS => "answers";
    /// `ledger:rejects` — on a comment that answered a hand-back, the hand-back (ledger #3071).
    REJECTS => "rejects";
    /// `ledger:noteTo` — on a dispatch note, the claim's principal, or its holder label.
    NOTE_TO => "noteTo";
    /// `ledger:noteHolder` — on a dispatch note, the holder label of the claim it was sent to.
    NOTE_HOLDER => "noteHolder";
    /// `ledger:noteEpoch` — on a dispatch note, the claim epoch it was sent at.
    NOTE_EPOCH => "noteEpoch";
    /// `ledger:noteGrant` — on a dispatch note, the grant IRI the write was admitted under.
    NOTE_GRANT => "noteGrant";
    /// `ledger:acks` — on a worker's comment, a dispatch note it acknowledges (ledger #3718).
    ACKS => "acks";
    /// `ledger:editKind` — which edit an edit event records.
    EDIT_KIND => "editKind";
    /// `ledger:stateFrom` — the state a `state` edit left, as the update found it.
    STATE_FROM => "stateFrom";
    /// `ledger:stateTo` — the state a `state` edit moved to.
    STATE_TO => "stateTo";
    /// `ledger:lifecycleVersion` — the lifecycle version a `state` edit was checked against.
    LIFECYCLE_VERSION => "lifecycleVersion";
    /// `ledger:editLabel` — the label a `label` or `unlabel` edit added or removed.
    EDIT_LABEL => "editLabel";
    /// `ledger:editTarget` — the other item of a link, or the target of an about.
    EDIT_TARGET => "editTarget";
    /// `ledger:editLinkType` — the link type of a `link` or `unlink` edit.
    EDIT_LINK_TYPE => "editLinkType";
    /// `ledger:editField` — the name of a field an `edit` changed, never its value.
    EDIT_FIELD => "editField";
    /// `ledger:DailyCounts`
    DAILY_COUNTS_CLASS => "DailyCounts";
    /// `ledger:date`
    DATE => "date";
    /// `ledger:closedCount`
    CLOSED_COUNT => "closedCount";

    /// `ledger:Item`
    ITEM_CLASS => "Item";
    /// `ledger:Comment`
    COMMENT_CLASS => "Comment";
    /// `ledger:Decision` — a comment recording a claimed decision.
    DECISION_CLASS => "Decision";
    /// `ledger:decidedBy` — the claimed decision maker.
    DECIDED_BY => "decidedBy";
    /// `ledger:decidedAt` — the claimed decision time.
    DECIDED_AT => "decidedAt";
    /// `ledger:DispatchNote` — a comment from the dispatcher to a claim's holder (ledger #3718).
    DISPATCH_NOTE_CLASS => "DispatchNote";
    /// `ledger:Replay` — a request token's remembered first answer (ledger #4059).
    REPLAY_CLASS => "Replay";
    /// `ledger:replayRecord` — that answer, as the hex of core's stable `Replay` encoding.
    REPLAY_RECORD => "replayRecord";
    /// `ledger:Tombstone`
    TOMBSTONE_CLASS => "Tombstone";
    /// `ledger:Counter`
    COUNTER_CLASS => "Counter";
    /// `ledger:Ledger`
    LEDGER_CLASS => "Ledger";
    /// `ledger:Policy`
    POLICY_CLASS => "Policy";
    /// `ledger:Selection`
    SELECTION_CLASS => "Selection";
    /// `ledger:Ranking`
    RANKING_CLASS => "Ranking";
    /// `ledger:Exclusion`
    EXCLUSION_CLASS => "Exclusion";
    /// `ledger:ExclusionCount`
    EXCLUSION_COUNT_CLASS => "ExclusionCount";
    /// `ledger:Status`
    STATUS_CLASS => "Status";
    /// `ledger:CloseReason`
    CLOSE_REASON_CLASS => "CloseReason";
    /// `ledger:open` — the status value.
    OPEN => "open";
    /// `ledger:closed` — the status value.
    CLOSED => "closed";
    /// `ledger:done`
    DONE => "done";
    /// `ledger:wontfix`
    WONTFIX => "wontfix";
    /// `ledger:duplicate`
    DUPLICATE => "duplicate";
    /// `ledger:superseded`
    SUPERSEDED => "superseded";
    /// `ledger:auditNoChange`
    AUDIT_NO_CHANGE => "auditNoChange";
    /// `ledger:number`
    NUMBER => "number";
    /// `ledger:body`
    BODY => "body";
    /// Derived ledger-digest/1 of an item's replaceable fields, emitted only on read.
    DIGEST => "digest";
    /// Derived ledger-claim-digest/1 of an item's claim, emitted only on read (ledger #5487).
    CLAIM_DIGEST => "claimDigest";
    /// `ledger:status`
    STATUS => "status";
    /// `ledger:closedReason`
    CLOSED_REASON => "closedReason";
    /// `ledger:priority`
    PRIORITY => "priority";
    /// `ledger:deferred`
    DEFERRED => "deferred";
    /// `ledger:revisitBy` — the date a deferred item is due for review (an `xsd:date`).
    REVISIT_BY => "revisitBy";
    /// `ledger:about`
    ABOUT => "about";
    /// `ledger:revision`
    REVISION => "revision";
    /// `ledger:raised` — when the claim AROSE (an `xsd:date`), apart from `dcterms:created`.
    RAISED => "raised";
    /// `ledger:key` — the caller's own name for an item, unique per ledger.
    KEY => "key";
    /// `ledger:keyFingerprint` — a keyed append's filing as a `sha256:` digest (ledger #4058).
    KEY_FINGERPRINT => "keyFingerprint";
    /// `ledger:commentKey` — the caller's own name for a comment, apart from `ledger:key`.
    COMMENT_KEY => "commentKey";
    /// `ledger:eventKey` — an imported event's id at its source, unique per ledger.
    EVENT_KEY => "eventKey";
    /// `ledger:label`
    LABEL => "label";
    /// `ledger:author`
    AUTHOR => "author";
    /// `ledger:claimedBy`
    CLAIMED_BY => "claimedBy";
    /// `ledger:claimedAt`
    CLAIMED_AT => "claimedAt";
    /// `ledger:purpose`
    PURPOSE => "purpose";
    /// `ledger:onItem`
    ON_ITEM => "onItem";
    /// `ledger:blocks`
    BLOCKS => "blocks";
    /// `ledger:parent`
    PARENT => "parent";
    /// `ledger:related`
    RELATED => "related";
    /// `ledger:causedBy` — the item or pull request that introduced a defect.
    CAUSED_BY => "causedBy";
    /// `ledger:deletedItem`
    DELETED_ITEM => "deletedItem";
    /// `ledger:recoverable`
    RECOVERABLE => "recoverable";
    /// `ledger:quadCount`
    QUAD_COUNT => "quadCount";
    /// `ledger:purgedAt`
    PURGED_AT => "purgedAt";
    /// `ledger:purgeReason`
    PURGE_REASON => "purgeReason";
    /// `ledger:purgedBy`
    PURGED_BY => "purgedBy";
    /// `ledger:reason`
    REASON => "reason";
    /// `ledger:lastNumber`
    LAST_NUMBER => "lastNumber";
    /// `ledger:policy`
    POLICY => "policy";
    /// `ledger:weighs`
    WEIGHS => "weighs";
    /// `ledger:graph`
    LEDGER_GRAPH => "graph";
    /// `ledger:itemCount`
    ITEM_COUNT => "itemCount";
    /// `ledger:openCount`
    OPEN_COUNT => "openCount";
    /// `ledger:readyCount`
    READY_COUNT => "readyCount";
    /// Computed state of a condition.
    CONDITION_STATE => "conditionState";
    /// Computed class of a missing row.
    MISSING_ROW_CLASS => "missingClass";
    /// Number of open items whose close condition is stuck.
    CONDITION_STUCK_COUNT => "conditionStuckCount";
    /// `ledger:excludedCount`
    EXCLUDED_COUNT => "excludedCount";
    /// `ledger:exclusionCount`
    EXCLUSION_COUNT => "exclusionCount";
    /// `ledger:exclusionSize`
    EXCLUSION_SIZE => "exclusionSize";
    /// `ledger:ranking`
    RANKING => "ranking";
    /// `ledger:excluded`
    EXCLUDED => "excluded";
    /// `ledger:rank`
    RANK => "rank";
    /// `ledger:item`
    ITEM => "item";
    /// `ledger:score`
    SCORE => "score";
    /// `ledger:because`
    BECAUSE => "because";
    /// `ledger:leverage`
    LEVERAGE => "leverage";
    /// `ledger:Lifecycle` — the legal states of an item, as a resource.
    LIFECYCLE_CLASS => "Lifecycle";
    /// `ledger:LifecycleState` — one of them.
    LIFECYCLE_STATE_CLASS => "LifecycleState";
    /// `ledger:hasState` — a lifecycle's states.
    HAS_STATE => "hasState";
    /// `ledger:order` — a state's position in its lifecycle.
    ORDER => "order";
    /// `ledger:inFlight` — whether an item in this state is being worked.
    IN_FLIGHT => "inFlight";
    /// `ledger:drain` — who picks an item up from a state outside the flight.
    DRAIN => "drain";
    /// `ledger:movesTo` — a state an item may go to from this one.
    MOVES_TO => "movesTo";
    /// `ledger:state` — the one lifecycle state an item is in; absent means `filed`.
    STATE => "state";
    /// `ledger:stateAt` — when the item entered its current state.
    STATE_AT => "stateAt";
    /// `ledger:stateToken` — the receipt of the transition that set the current state.
    STATE_TOKEN => "stateToken";
    /// `ledger:ClaimKind` — machine, agent or person.
    CLAIM_KIND_CLASS => "ClaimKind";
    /// `ledger:machine` — a claim held by a loop, a client, a service.
    MACHINE => "machine";
    /// `ledger:agent` — a claim held by an LLM agent (since 0.11.0).
    AGENT => "agent";
    /// `ledger:person` — a claim held by a person.
    PERSON => "person";
    /// `ledger:claimKind` — who holds the claim, as the HOST stamped it.
    CLAIM_KIND => "claimKind";
    /// `ledger:lease` — how long the claim was taken for (`xsd:duration`).
    LEASE => "lease";
    /// `ledger:leaseExpires` — when the lease runs out, from the kernel's clock.
    LEASE_EXPIRES => "leaseExpires";
    /// `ledger:claimPrincipal` — the principal the claim was taken AS (ledger #1199).
    CLAIM_PRINCIPAL => "claimPrincipal";
    /// `ledger:claimEpoch` — the fencing epoch of the item's latest claim (ledger #3205).
    CLAIM_EPOCH => "claimEpoch";
    /// `ledger:WaitPlace` — one waiter's place in an item's claim queue (ledger #4455).
    WAIT_PLACE_CLASS => "WaitPlace";
    /// `ledger:waitsOn` — the item a place in a claim queue waits on.
    WAITS_ON => "waitsOn";
    /// `ledger:waiter` — the holder label a waiter will claim under.
    WAITER => "waiter";
    /// `ledger:waiterPrincipal` — the principal a waiter joined as, from its capability.
    WAITER_PRINCIPAL => "waiterPrincipal";
    /// `ledger:askedAt` — when a waiter took its place, from the kernel clock.
    ASKED_AT => "askedAt";
    /// `ledger:waitSeq` — a place's order in its item's queue; on the item, the last issued.
    WAIT_SEQ => "waitSeq";
    /// `ledger:waitExpires` — when a place lapses unless renewed.
    WAIT_EXPIRES => "waitExpires";
    /// `ledger:waitPoll` — how often a waiter said it looks, which bounds its offer.
    WAIT_POLL => "waitPoll";
    /// `ledger:offeredTo` — the place a released item is offered to.
    OFFERED_TO => "offeredTo";
    /// `ledger:offerExpires` — when the standing offer ends.
    OFFER_EXPIRES => "offerExpires";
    /// `ledger:offerAfterEpoch` — the claim epoch whose release made the offer.
    OFFER_AFTER_EPOCH => "offerAfterEpoch";
    /// `ledger:overrodeOffer` — the place whose standing offer a dispatcher's claim passed.
    OVERRODE_OFFER => "overrodeOffer";
    /// `ledger:awaiting` — who the item waits on after a hand-back (ledger #1199).
    AWAITING => "awaiting";
    /// `ledger:awaitingAt` — when the latest hand-back decision set or cleared awaiting.
    AWAITING_AT => "awaitingAt";
    /// `ledger:committer` — the principal the door minted for the write (ledger #2827).
    COMMITTER => "committer";
    /// `ledger:committedAt` — when the write landed, from the kernel clock (ledger #2827).
    COMMITTED_AT => "committedAt";
    /// `ledger:authorSource` — how an author was admitted (ledger #2827).
    AUTHOR_SOURCE => "authorSource";
    /// `ledger:createdSource` — `import` when `dcterms:created` is a claimed date.
    CREATED_SOURCE => "createdSource";
    /// `ledger:modifiedSource` — `import` when `dcterms:modified` is a claimed date.
    MODIFIED_SOURCE => "modifiedSource";
    /// `ledger:claimedModified` — the `dcterms:modified` an import principal last claimed.
    CLAIMED_MODIFIED => "claimedModified";
    /// `ledger:Importer` — an import or sync principal, read from the participants graph.
    IMPORTER_CLASS => "Importer";
    /// `ledger:SessionSummary` — an agent run's content-free record, on its hand-back (#3022).
    SESSION_SUMMARY_CLASS => "SessionSummary";
    /// `ledger:SessionSummaryShape` — the closed SHACL shape every summary is checked against.
    SESSION_SUMMARY_SHAPE => "SessionSummaryShape";
    /// `ledger:Checkpoint` — a holder's bounded record of where its work stands (ledger #5456).
    CHECKPOINT_CLASS => "Checkpoint";
    /// `ledger:CheckpointShape` — the closed SHACL shape every checkpoint is checked against.
    CHECKPOINT_SHAPE => "CheckpointShape";
    /// `ledger:CheckpointFinding` — one finding of a checkpoint.
    CHECKPOINT_FINDING_CLASS => "CheckpointFinding";
    /// `ledger:CheckpointFindingShape` — the closed SHACL shape every finding is checked against.
    CHECKPOINT_FINDING_SHAPE => "CheckpointFindingShape";
    /// `ledger:checkpointEpoch` — the claim epoch a checkpoint was written at.
    CHECKPOINT_EPOCH => "checkpointEpoch";
    /// `ledger:checkpointHolder` — the holder label of that claim.
    CHECKPOINT_HOLDER => "checkpointHolder";
    /// `ledger:checkpointLeaseUntil` — the claim's lease end, read in the writing update.
    CHECKPOINT_LEASE_UNTIL => "checkpointLeaseUntil";
    /// `ledger:supersedes` — the item's latest checkpoint before this one.
    SUPERSEDES => "supersedes";
    /// `ledger:checkpointBy` — `agent` or `loop`, as the poster claims.
    CHECKPOINT_BY => "checkpointBy";
    /// `ledger:checkpointNext` — the next action.
    CHECKPOINT_NEXT => "checkpointNext";
    /// `ledger:checkpointWork` — where the code is.
    CHECKPOINT_WORK => "checkpointWork";
    /// `ledger:checkpointBranch`
    CHECKPOINT_BRANCH => "checkpointBranch";
    /// `ledger:checkpointCommit`
    CHECKPOINT_COMMIT => "checkpointCommit";
    /// `ledger:checkpointDone`
    CHECKPOINT_DONE => "checkpointDone";
    /// `ledger:checkpointFinding`
    CHECKPOINT_FINDING => "checkpointFinding";
    /// `ledger:checkpointChoice`
    CHECKPOINT_CHOICE => "checkpointChoice";
    /// `ledger:checkpointBlocker`
    CHECKPOINT_BLOCKER => "checkpointBlocker";
    /// `ledger:checkpointOpen`
    CHECKPOINT_OPEN => "checkpointOpen";
    /// `ledger:checkpointArtifact`
    CHECKPOINT_ARTIFACT => "checkpointArtifact";
    /// `ledger:findingOf` — the checkpoint a finding belongs to.
    FINDING_OF => "findingOf";
    /// `ledger:findingOrder` — a finding's position, from 1.
    FINDING_ORDER => "findingOrder";
    /// `ledger:findingText`
    FINDING_TEXT => "findingText";
    /// `ledger:findingVerified` — whether the WRITER says it checked the finding.
    FINDING_VERIFIED => "findingVerified";
    /// `ledger:findingEvidence`
    FINDING_EVIDENCE => "findingEvidence";
    /// `ledger:sessionId` — the harness's own session id.
    SESSION_ID => "sessionId";
    /// `ledger:sessionItem` — the item a session summary is about.
    SESSION_ITEM => "sessionItem";
    /// `ledger:sessionItemNumber` — the item's number, so the summaries graph names it (#3661).
    SESSION_ITEM_NUMBER => "sessionItemNumber";
    /// `ledger:handBackEvent` — the hand-back comment a session summary is recorded on.
    HAND_BACK_EVENT => "handBackEvent";
    /// `ledger:machineName` — the machine the session ran on.
    MACHINE_NAME => "machineName";
    /// `ledger:harness` — `claude` or `codex`.
    HARNESS => "harness";
    /// `ledger:model` — the model the session ran.
    MODEL => "model";
    /// `ledger:exitStatus` — the harness process's exit status.
    EXIT_STATUS => "exitStatus";
    /// `ledger:wallClockMs` — the session's wall-clock time, in milliseconds.
    WALL_CLOCK_MS => "wallClockMs";
    /// `ledger:turns` — the session's turns.
    TURNS => "turns";
    /// `ledger:toolCalls` — the session's tool calls.
    TOOL_CALLS => "toolCalls";
    /// `ledger:inputTokens` — uncached input tokens.
    INPUT_TOKENS => "inputTokens";
    /// `ledger:cachedInputTokens` — input tokens read from a cache.
    CACHED_INPUT_TOKENS => "cachedInputTokens";
    /// `ledger:cacheCreationTokens` — input tokens written to a cache.
    CACHE_CREATION_TOKENS => "cacheCreationTokens";
    /// `ledger:outputTokens` — output tokens.
    OUTPUT_TOKENS => "outputTokens";
    /// `ledger:AliasScheme` — a registered alias scheme and its owner (ledger #2828).
    ALIAS_SCHEME_CLASS => "AliasScheme";
    /// `ledger:Alias` — one `(scheme, value)` pair naming one item (ledger #2828).
    ALIAS_CLASS => "Alias";
    /// `ledger:schemeName` — a scheme's name, as typed in `{scheme}:{value}`.
    SCHEME_NAME => "schemeName";
    /// `ledger:schemeOwner` — the one principal that may add aliases in a scheme.
    SCHEME_OWNER => "schemeOwner";
    /// `ledger:aliasScheme` — the scheme an alias is in.
    ALIAS_SCHEME => "aliasScheme";
    /// `ledger:aliasValue` — an alias's value within its scheme, as given.
    ALIAS_VALUE => "aliasValue";
    /// `ledger:aliasOf` — the item an alias names.
    ALIAS_OF => "aliasOf";
    /// `ledger:Link` — an edge to an item of ANOTHER ledger, in the subject's graph (ledger 2829).
    LINK_CLASS => "Link";
    /// `ledger:Mirror` — what the target's graph knows of such an edge (ledger #2829).
    MIRROR_CLASS => "Mirror";
    /// `ledger:linkType` — `ledger:blocks`, `ledger:parent`, `ledger:related` or `ledger:causedBy`.
    LINK_TYPE => "linkType";
    /// `ledger:linkTarget` — the item of another ledger a `ledger:Link` points at.
    LINK_TARGET => "linkTarget";
    /// `ledger:mirrorOf` — the subject, in another ledger, a `ledger:Mirror` reflects.
    MIRROR_OF => "mirrorOf";
    /// `ledger:subjectOpen` — whether that subject is open.
    SUBJECT_OPEN => "subjectOpen";
    /// `ledger:linkPresent` — whether the edge a mirror reflects still exists.
    LINK_PRESENT => "linkPresent";
    /// `ledger:mirrorVersion` — the subject's event count the mirror was written from.
    MIRROR_VERSION => "mirrorVersion";
    /// `ledger:mirrorFormat` — a mirror's shape (ledger #5136): absent before 0.27.9, `2` adds the close facts.
    MIRROR_FORMAT => "mirrorFormat";
    /// `ledger:subjectClosedReason` — a closed subject's standing close reason, on a format-2 mirror.
    SUBJECT_CLOSED_REASON => "subjectClosedReason";
    /// `ledger:subjectEvidence` — an evidence IRI of a closed subject's standing close, on a format-2 mirror.
    SUBJECT_EVIDENCE => "subjectEvidence";
    /// `ledger:Condition` — a declared close condition on one item (ledger #4825).
    CONDITION_CLASS => "Condition";
    /// `ledger:closeWhen` — an item's close condition, at most one.
    CLOSE_WHEN => "closeWhen";
    /// `ledger:readyWhen` — an item's ready condition, at most one.
    READY_WHEN => "readyWhen";
    /// `ledger:revisitWhen` — a deferred item's revisit condition, at most one (ledger #4935).
    REVISIT_WHEN => "revisitWhen";
    /// `ledger:Requirement` — one part of a condition.
    REQUIREMENT_CLASS => "Requirement";
    /// `ledger:requires` — from a condition to each requirement; every one must hold.
    REQUIRES => "requires";
    /// `ledger:partyLink` — a requirement's parties are the items linked by this link.
    PARTY_LINK => "partyLink";
    /// `ledger:partyLabel` — only linked items holding this label are parties.
    PARTY_LABEL => "partyLabel";
    /// `ledger:partyPrincipal` — a principal party, repeatable.
    PARTY_PRINCIPAL => "partyPrincipal";
    /// `ledger:evidenceKind` — a kind every party's part must carry.
    EVIDENCE_KIND => "evidenceKind";
    /// `ledger:minParties` — the fewest item parties a requirement holds with.
    MIN_PARTIES => "minParties";
    /// `ledger:overridable` — false forbids a close that overrides the condition.
    OVERRIDABLE => "overridable";
    /// `ledger:Acknowledgment` — a principal party's part, a comment of its own kind.
    ACKNOWLEDGMENT_CLASS => "Acknowledgment";
    /// `ledger:acknowledges` — the requirement an acknowledgment is for.
    ACKNOWLEDGES => "acknowledges";
    /// `ledger:withdraws` — a party taking back its own acknowledgment.
    WITHDRAWS => "withdraws";
    /// `ledger:EvidenceKind` — a host-registered kind of evidence.
    EVIDENCE_KIND_CLASS => "EvidenceKind";
    /// `ledger:iriPattern` — the pattern an evidence IRI of a kind matches.
    IRI_PATTERN => "iriPattern";
    /// `ledger:overrodeCondition` — on a close's status event, the condition it overrode.
    OVERRODE_CONDITION => "overrodeCondition";
    /// `ledger:overrideReason` — the closer's reason for the override, in words.
    OVERRIDE_REASON => "overrideReason";
    /// `ledger:overrodeMissing` — each party still missing when the override closed it.
    OVERRODE_MISSING => "overrodeMissing";
    /// `ledger:Missing` — on the condition resource's Turtle face, one thing still missing.
    MISSING_CLASS => "Missing";
    /// `ledger:requirement` — the requirement a `ledger:Missing` is about.
    MISSING_REQUIREMENT => "requirement";
    /// `ledger:party` — the party a `ledger:Missing` is about, when it names one.
    MISSING_PARTY => "party";
    /// `ledger:why` — what is missing, in words.
    MISSING_WHY => "why";
    /// `ledger:conditionHeld` — transient, inside one close's update only: never stored.
    CONDITION_HELD => "conditionHeld";
}

/// The `@prefix` header every Turtle face this module emits carries.
pub const PREFIXES: &str = concat!(
    "@prefix ledger: <https://ikigai-rs.dev/ns/ledger#> .\n",
    "@prefix dcterms: <http://purl.org/dc/terms/> .\n",
    "@prefix prov: <http://www.w3.org/ns/prov#> .\n",
    "@prefix sig: <https://ikigai-rs.dev/ns/sign#> .\n",
    "@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n",
);

/// This crate's own classes other than [`ITEM_CLASS`] — the bookkeeping a ledger keeps
/// about itself. None of them is a LEVEL of item, so `append kind=` refuses them.
pub const STRUCTURAL_CLASSES: [&str; 33] = [
    COMMENT_CLASS,
    REPLAY_CLASS,
    DISPATCH_NOTE_CLASS,
    TOMBSTONE_CLASS,
    COUNTER_CLASS,
    LEDGER_CLASS,
    POLICY_CLASS,
    SELECTION_CLASS,
    RANKING_CLASS,
    EXCLUSION_CLASS,
    EXCLUSION_COUNT_CLASS,
    STATUS_CLASS,
    CLOSE_REASON_CLASS,
    LIFECYCLE_CLASS,
    LIFECYCLE_STATE_CLASS,
    CLAIM_KIND_CLASS,
    IMPORTER_CLASS,
    ALIAS_SCHEME_CLASS,
    ALIAS_CLASS,
    STATUS_EVENT_CLASS,
    CLAIM_EVENT_CLASS,
    RELEASE_EVENT_CLASS,
    EDIT_EVENT_CLASS,
    LAPSE_EVENT_CLASS,
    WAIT_PLACE_CLASS,
    LINK_CLASS,
    MIRROR_CLASS,
    TRANSITION_CLASS,
    CONDITION_CLASS,
    REQUIREMENT_CLASS,
    ACKNOWLEDGMENT_CLASS,
    EVIDENCE_KIND_CLASS,
    MISSING_CLASS,
];

/// The close reasons, as `(short name, IRI)` — the `one_of` an ArgSpec declares and the
/// value a caller writes.
pub const CLOSE_REASONS: [(&str, &str); 5] = [
    ("done", DONE),
    ("wontfix", WONTFIX),
    ("duplicate", DUPLICATE),
    ("superseded", SUPERSEDED),
    ("audit-no-change", AUDIT_NO_CHANGE),
];

/// The link types, as `(short name, predicate IRI)`.
pub const LINK_TYPES: [(&str, &str); 4] = [
    ("blocks", BLOCKS),
    ("parent", PARENT),
    ("related", RELATED),
    ("caused-by", CAUSED_BY),
];

/// The IRI for a close reason's short name.
pub fn close_reason(name: &str) -> Option<&'static str> {
    CLOSE_REASONS
        .iter()
        .find(|(short, _)| *short == name)
        .map(|(_, iri)| *iri)
}

/// The short name for a close-reason IRI.
pub fn close_reason_name(iri: &str) -> Option<&'static str> {
    CLOSE_REASONS
        .iter()
        .find(|(_, term)| *term == iri)
        .map(|(short, _)| *short)
}

/// The predicate for a link type's short name.
pub fn link_predicate(name: &str) -> Option<&'static str> {
    LINK_TYPES
        .iter()
        .find(|(short, _)| *short == name)
        .map(|(_, iri)| *iri)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ★ The constants and the graph are one artifact or they are two, and two is how a
    /// module ships a predicate nothing defines. The conformance walk's `VOCABULARY`
    /// check would catch an undefined term only in a face it actually probes; this
    /// catches every term the module can write, including the ones on paths a probe
    /// never takes (a tombstone, an exclusion).
    #[test]
    fn every_term_this_module_writes_is_defined_in_the_vocabulary() {
        let missing: Vec<&str> = ALL
            .iter()
            .copied()
            .filter(|iri| {
                let local = iri.trim_start_matches(LEDGER_NS);
                !VOCABULARY_TTL.contains(&format!("ledger:{local} a "))
            })
            .collect();
        assert!(
            missing.is_empty(),
            "these terms are written by the code and defined nowhere in vocabulary.ttl: \
             {missing:?}"
        );
    }

    /// A lifecycle a host wrote names this term, so its spelling is a contract.
    #[test]
    fn moves_to_is_the_term_a_lifecycle_document_writes() {
        assert_eq!(MOVES_TO, "https://ikigai-rs.dev/ns/ledger#movesTo");
        assert!(ALL.contains(&MOVES_TO));
        assert!(VOCABULARY_TTL.contains("ledger:movesTo a rdf:Property"));
    }

    /// A lifecycle a host wrote may name this term and a query over the events does, so its
    /// spelling is a contract.
    #[test]
    fn lifecycle_version_is_the_term_a_state_event_writes() {
        assert_eq!(
            LIFECYCLE_VERSION,
            "https://ikigai-rs.dev/ns/ledger#lifecycleVersion"
        );
        assert!(ALL.contains(&LIFECYCLE_VERSION));
        assert!(VOCABULARY_TTL.contains("ledger:lifecycleVersion a rdf:Property"));
    }

    #[test]
    fn the_detector_would_notice_an_undefined_term() {
        assert!(!VOCABULARY_TTL.contains("ledger:invented a "));
    }
}
