use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::records::*;

/// What happened: the event type and its payload, a full record in most cases.
macro_rules! bodies {
    ($($name:ident($payload:ident) = $tag:literal),* $(,)?) => {
        /// The event types of `OrchestrationV2DomainEvent` (`orchestrationV2.ts:2505-2660`)
        /// with their payloads. A payload is the whole record after the change,
        /// except for the four types whose payload has its own name.
        // Records are large and events are moved often.
        #[derive(Clone, Debug, PartialEq)]
        pub enum EventBody { $($name(Box<$payload>)),* }

        impl EventBody {
            pub const TYPES: &'static [&'static str] = &[$($tag),*];

            /// The `type` of the event.
            pub fn kind(&self) -> &'static str {
                match self { $(Self::$name(_) => $tag),* }
            }

            /// `None` for a type this build does not know. Rows of a newer
            /// upstream stay in the log and readers skip them.
            pub fn from_json(kind: &str, payload: Value) -> Option<Result<Self, serde_json::Error>> {
                match kind {
                    $($tag => Some(serde_json::from_value(payload).map(|p| Self::$name(Box::new(p)))),)*
                    _ => None,
                }
            }

            /// The payload as upstream stores it.
            pub fn payload_json(&self) -> Result<Value, serde_json::Error> {
                match self { $(Self::$name(payload) => talia_contracts::stored::to_value(payload)),* }
            }

            fn serialize_payload<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
                match self { $(Self::$name(payload) => map.serialize_entry("payload", payload)),* }
            }
        }
    };
}

bodies! {
    ThreadCreated(Thread) = "thread.created",
    ThreadArchived(Thread) = "thread.archived",
    ThreadUnarchived(Thread) = "thread.unarchived",
    ThreadDeleted(Thread) = "thread.deleted",
    ThreadSettled(Thread) = "thread.settled",
    ThreadUnsettled(Thread) = "thread.unsettled",
    ThreadSnoozed(Thread) = "thread.snoozed",
    ThreadUnsnoozed(Thread) = "thread.unsnoozed",
    ThreadPinned(Thread) = "thread.pinned",
    ThreadAutoSettleSet(Thread) = "thread.auto-settle-set",
    ThreadUnpinned(Thread) = "thread.unpinned",
    ThreadPinReordered(Thread) = "thread.pin-reordered",
    ThreadActiveReordered(Thread) = "thread.active-reordered",
    ThreadTagsUpdated(Thread) = "thread.tags-updated",
    ThreadToolOverridesUpdated(Thread) = "thread.tool-overrides-updated",
    ThreadVisited(Thread) = "thread.visited",
    ThreadMarkedUnread(Thread) = "thread.marked-unread",
    ThreadMetadataUpdated(Thread) = "thread.metadata-updated",
    ThreadPullRequestSynced(Thread) = "thread.pull-request-synced",
    ThreadIssueSynced(Thread) = "thread.issue-synced",
    ThreadRuntimeModeUpdated(Thread) = "thread.runtime-mode-updated",
    ThreadInteractionModeUpdated(Thread) = "thread.interaction-mode-updated",
    ThreadModelSelectionUpdated(Thread) = "thread.model-selection-updated",
    ThreadProviderSwitched(Thread) = "thread.provider-switched",
    ThreadGuestShareUpdated(Thread) = "thread.guest-share-updated",
    ThreadPullRequestLinkUpdated(PullRequestLink) = "thread.pull-request-link-updated",
    ThreadVisitRecorded(ThreadVisit) = "thread.visit-recorded",
    RunCreated(Run) = "run.created",
    RunUpdated(Run) = "run.updated",
    RunBackgroundWorkCancelled(RunBackgroundWorkCancelled) = "run.background-work-cancelled",
    RunOutputSubmitted(RunOutputSubmitted) = "run.output-submitted",
    RunAttemptCreated(RunAttempt) = "run-attempt.created",
    RunAttemptUpdated(RunAttempt) = "run-attempt.updated",
    NodeUpdated(Node) = "node.updated",
    SubagentUpdated(Subagent) = "subagent.updated",
    ProviderSessionAttached(ProviderSession) = "provider-session.attached",
    ProviderSessionUpdated(ProviderSession) = "provider-session.updated",
    ProviderSessionDetached(ProviderSessionDetached) = "provider-session.detached",
    ProviderThreadUpdated(ProviderThread) = "provider-thread.updated",
    ProviderTurnUpdated(ProviderTurn) = "provider-turn.updated",
    RuntimeRequestUpdated(RuntimeRequest) = "runtime-request.updated",
    MessageUpdated(Message) = "message.updated",
    TurnItemUpdated(TurnItem) = "turn-item.updated",
    PlanUpdated(Plan) = "plan.updated",
    CheckpointScopeCreated(CheckpointScope) = "checkpoint-scope.created",
    CheckpointCaptured(Checkpoint) = "checkpoint.captured",
    CheckpointRollbackRequested(RollbackRequest) = "checkpoint.rollback-requested",
    ContextHandoffUpdated(ContextHandoff) = "context-handoff.updated",
    ContextTransferCreated(ContextTransfer) = "context-transfer.created",
    ContextTransferUpdated(ContextTransfer) = "context-transfer.updated",
}

/// An event before it has an id. Handlers build these.
#[derive(Clone, Debug, PartialEq)]
pub struct EventDraft {
    pub thread_id: ThreadId,
    pub run_id: Option<RunId>,
    pub node_id: Option<NodeId>,
    pub driver: Option<ProviderDriverKind>,
    pub provider_instance_id: Option<ProviderInstanceId>,
    pub raw_event_id: Option<RawEventId>,
    /// Ends state no work is driving; the thread's activity time does not move.
    pub cleanup: bool,
    pub occurred_at: Timestamp,
    pub body: EventBody,
}

impl EventDraft {
    pub fn new(thread_id: ThreadId, occurred_at: Timestamp, body: EventBody) -> Self {
        Self {
            thread_id,
            run_id: None,
            node_id: None,
            driver: None,
            provider_instance_id: None,
            raw_event_id: None,
            cleanup: false,
            occurred_at,
            body,
        }
    }

    pub fn run(mut self, run_id: RunId) -> Self {
        self.run_id = Some(run_id);
        self
    }

    pub fn node(mut self, node_id: NodeId) -> Self {
        self.node_id = Some(node_id);
        self
    }

    pub fn instance(mut self, instance_id: ProviderInstanceId) -> Self {
        self.provider_instance_id = Some(instance_id);
        self
    }

    pub fn with_id(self, id: EventId) -> Event {
        Event { id, draft: self }
    }
}

/// `OrchestrationV2DomainEvent`. Derefs to its [`EventDraft`].
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub id: EventId,
    pub draft: EventDraft,
}

impl std::ops::Deref for Event {
    type Target = EventDraft;
    fn deref(&self) -> &EventDraft {
        &self.draft
    }
}

/// An event with its place in the log. `command_id` is absent on some old rows.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredEvent {
    pub sequence: i64,
    pub command_id: Option<CommandId>,
    pub event: Event,
}

/// Keys in the order of upstream's schema: the shared fields, `type`, `payload`.
impl Serialize for Event {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("id", &self.id)?;
        map.serialize_entry("threadId", &self.thread_id)?;
        if let Some(id) = &self.run_id {
            map.serialize_entry("runId", id)?;
        }
        if let Some(id) = &self.node_id {
            map.serialize_entry("nodeId", id)?;
        }
        if let Some(driver) = &self.driver {
            map.serialize_entry("driver", driver)?;
        }
        if let Some(id) = &self.provider_instance_id {
            map.serialize_entry("providerInstanceId", id)?;
        }
        if let Some(id) = &self.raw_event_id {
            map.serialize_entry("rawEventId", id)?;
        }
        if self.cleanup {
            map.serialize_entry("cleanup", &true)?;
        }
        map.serialize_entry("occurredAt", &self.occurred_at)?;
        map.serialize_entry("type", self.body.kind())?;
        self.body.serialize_payload(&mut map)?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for Event {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            id: EventId,
            thread_id: ThreadId,
            run_id: Option<RunId>,
            node_id: Option<NodeId>,
            driver: Option<ProviderDriverKind>,
            provider_instance_id: Option<ProviderInstanceId>,
            raw_event_id: Option<RawEventId>,
            #[serde(default)]
            cleanup: bool,
            occurred_at: Timestamp,
            r#type: String,
            payload: Map<String, Value>,
        }
        let raw = Raw::deserialize(deserializer)?;
        let body = EventBody::from_json(&raw.r#type, Value::Object(raw.payload))
            .ok_or_else(|| D::Error::custom(format!("unknown event type {}", raw.r#type)))?
            .map_err(D::Error::custom)?;
        Ok(Self {
            id: raw.id,
            draft: EventDraft {
                thread_id: raw.thread_id,
                run_id: raw.run_id,
                node_id: raw.node_id,
                driver: raw.driver,
                provider_instance_id: raw.provider_instance_id,
                raw_event_id: raw.raw_event_id,
                cleanup: raw.cleanup,
                occurred_at: raw.occurred_at,
                body,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_keeps_its_json() {
        assert_eq!(EventBody::TYPES.len(), 50);
        let text = concat!(
            r#"{"id":"event:1","threadId":"t","runId":"r","providerInstanceId":"claudeAgent","#,
            r#""occurredAt":"2026-12-21T22:14:57.000Z","type":"run.output-submitted","#,
            r#""payload":{"runId":"r","output":{"value":1,"submittedAt":"x"}}}"#
        );
        let event: Event = serde_json::from_str(text).expect("reads");
        assert_eq!(event.body.kind(), "run.output-submitted");
        assert_eq!(serde_json::to_string(&event).expect("writes"), text);
    }
}
