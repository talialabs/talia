//! For clients that ask, an update that only appends text goes out as the
//! appended chunk (`withLiveTextDeltas` in `ThreadStream.ts`). A message and
//! the turn item that mirrors it go out as one.

use serde::Serialize;
use serde_json::Value;
use talia_contracts::OrchestrationV2PlanArtifactProposedPlanStatus as PlanStatus;
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_contracts::lit;
use talia_model::{EventBody, Message, MessageId, Plan, PlanId, Timestamp, TurnItem, TurnItemId};
use talia_prims::js::utf16_len;
use talia_timeline::Projection;
use talia_timeline::projection::Visibility;

use crate::Live;
use crate::encode::Recent;

/// `OrchestrationV2ThreadTextDelta`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TextDelta {
    kind: &'static str,
    sequence: i64,
    pub target: &'static str,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    mirror_item_id: Option<TurnItemId>,
    pub offset: usize,
    pub chunk: String,
    occurred_at: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mirror_updated_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    done: Option<bool>,
}

pub(crate) enum Out {
    Event(Box<Live>),
    Delta(Box<TextDelta>),
}

/// What a record appends to the one the client holds.
struct Appended {
    offset: usize,
    chunk: String,
    done: bool,
    updated_at: Timestamp,
}

fn appended(previous: &str, next: &str, done: bool, updated_at: Timestamp) -> Option<Appended> {
    let chunk = next.strip_prefix(previous)?;
    Some(Appended {
        offset: utf16_len(previous),
        chunk: chunk.to_owned(),
        done,
        updated_at,
    })
}

/// Whether two records differ only in the keys named.
fn same_except(left: &impl Serialize, right: &impl Serialize, ignored: &[&str]) -> bool {
    // The stored form keeps an absent field apart from a null one.
    let fields = |value: Result<Value, serde_json::Error>| {
        let mut value = value.ok()?;
        if let Value::Object(fields) = &mut value {
            fields.retain(|key, _| !ignored.contains(&key.as_str()));
        }
        Some(value)
    };
    let left = fields(talia_contracts::stored::to_value(left));
    left.is_some() && left == fields(talia_contracts::stored::to_value(right))
}

/// The text of the kinds of item that stream.
fn item_text(item: &TurnItem) -> Option<(&str, bool)> {
    match item {
        TurnItem::AssistantMessage(item) => Some((&item.text, item.streaming)),
        TurnItem::Reasoning(item) => Some((&item.text, item.streaming)),
        TurnItem::ProposedPlan(item) => Some((&item.markdown, item.streaming)),
        _ => None,
    }
}

fn completed_at(item: &TurnItem) -> (Option<Timestamp>, Option<Timestamp>) {
    match item {
        TurnItem::AssistantMessage(item) => (item.completed_at, Some(item.updated_at)),
        TurnItem::Reasoning(item) => (item.completed_at, Some(item.updated_at)),
        TurnItem::ProposedPlan(item) => (item.completed_at, Some(item.updated_at)),
        _ => (None, None),
    }
}

fn text_omitted(item: &TurnItem) -> bool {
    matches!(item, TurnItem::AssistantMessage(item) if item.text_omitted == Some(lit::True))
}

fn match_message(previous: Option<&Message>, next: &Message) -> Option<Appended> {
    let previous = previous?;
    if !previous.streaming
        || previous.id != next.id
        || previous.role != next.role
        || !same_except(previous, next, &["text", "updatedAt", "streaming"])
    {
        return None;
    }
    appended(&previous.text, &next.text, !next.streaming, next.updated_at)
}

fn match_item(previous: Option<&TurnItem>, next: &TurnItem) -> Option<Appended> {
    let previous = previous?;
    let (previous_text, previous_streaming) = item_text(previous)?;
    let (next_text, next_streaming) = item_text(next)?;
    if std::mem::discriminant(previous) != std::mem::discriminant(next)
        || !previous_streaming
        || talia_timeline::item::status(previous) != ItemStatus::Running
        || text_omitted(next)
    {
        return None;
    }
    let status = talia_timeline::item::status(next);
    let (next_completed, updated) = completed_at(next);
    let updated = updated?;
    if next_streaming {
        if status != ItemStatus::Running || next_completed != completed_at(previous).0 {
            return None;
        }
    } else if status != ItemStatus::Completed || next_completed != Some(updated) {
        return None;
    }
    let text_key = if matches!(next, TurnItem::ProposedPlan(_)) {
        "markdown"
    } else {
        "text"
    };
    let ignored = [text_key, "updatedAt", "streaming", "status", "completedAt"];
    if !same_except(previous, next, &ignored) {
        return None;
    }
    appended(previous_text, next_text, !next_streaming, updated)
}

struct PlanFacts<'a> {
    id: &'a PlanId,
    status: PlanStatus,
    markdown: Option<&'a str>,
}

fn plan_facts(plan: &Plan) -> PlanFacts<'_> {
    use talia_contracts::OrchestrationV2PlanArtifact as Artifact;
    match plan {
        Artifact::ProposedPlan(plan) => PlanFacts {
            id: &plan.id,
            status: plan.status,
            markdown: Some(&plan.markdown),
        },
        Artifact::TodoList(plan) => PlanFacts {
            id: &plan.id,
            status: plan.status,
            markdown: None,
        },
    }
}

/// The markdown of a plan that is still being written.
fn streamable(plan: &Plan) -> Option<&str> {
    let facts = plan_facts(plan);
    facts
        .markdown
        .filter(|_| matches!(facts.status, PlanStatus::Draft | PlanStatus::Active))
}

fn match_plan(previous: Option<&Plan>, next: &Plan) -> Option<Appended> {
    let previous = previous?;
    let next_text = streamable(next)?;
    let previous_text = streamable(previous)?;
    if plan_facts(previous).status != plan_facts(next).status
        || !same_except(previous, next, &["markdown"])
    {
        return None;
    }
    // A plan record has no timestamp of its own.
    appended(previous_text, next_text, false, Timestamp::default())
}

/// The records a client holds that may still grow.
#[derive(Default)]
pub(crate) struct Deltas {
    messages: Recent<MessageId, Message>,
    turn_items: Recent<TurnItemId, TurnItem>,
    plans: Recent<PlanId, Plan>,
}

impl Deltas {
    fn record_message(&mut self, message: &Message) {
        if message.streaming {
            self.messages.remember(message.id.clone(), message.clone());
        } else {
            self.messages.remove(&message.id);
        }
    }

    fn record_item(&mut self, item: &TurnItem) {
        let id = talia_timeline::item::id(item).clone();
        let streams = item_text(item).is_some_and(|(_, streaming)| streaming)
            && talia_timeline::item::status(item) == ItemStatus::Running
            && !text_omitted(item);
        if streams {
            self.turn_items.remember(id, item.clone());
        } else {
            self.turn_items.remove(&id);
        }
    }

    fn record_plan(&mut self, plan: &Plan) {
        let id = plan_facts(plan).id.clone();
        if streamable(plan).is_some() {
            self.plans.remember(id, plan.clone());
        } else {
            self.plans.remove(&id);
        }
    }

    /// Mirrors what a client restores from the snapshot, which may omit local
    /// rows from `turnItems` and blank a message's mirrored text.
    pub fn snapshot(&mut self, records: &Projection, omits_local: bool) {
        *self = Self::default();
        for message in records.messages.iter().filter(|message| message.streaming) {
            self.record_message(message);
        }
        for plan in records
            .plans
            .iter()
            .filter(|plan| streamable(plan).is_some())
        {
            self.record_plan(plan);
        }
        let local = records.visible_turn_items.iter().filter(|row| {
            omits_local
                && (row.visibility == Visibility::Local
                    || row.source_thread_id == records.thread.id)
        });
        for item in records.turn_items.iter().chain(local.map(|row| &row.item)) {
            if !item_text(item).is_some_and(|(_, streaming)| streaming)
                || talia_timeline::item::status(item) != ItemStatus::Running
            {
                continue;
            }
            match &**item {
                TurnItem::AssistantMessage(blank) if blank.text_omitted.is_some() => {
                    let message = records
                        .messages
                        .iter()
                        .find(|message| message.id == blank.message_id);
                    if let Some(message) = message {
                        let mut restored = blank.clone();
                        restored.text_omitted = None;
                        restored.text.clone_from(&message.text);
                        self.record_item(&TurnItem::AssistantMessage(restored));
                    }
                }
                item => self.record_item(item),
            }
        }
    }

    /// The turn item event after a record event, when it appends the same
    /// chunk.
    fn mirror(
        &self,
        record: &Live,
        next: Option<&Live>,
        mirrors: impl Fn(&TurnItem) -> bool,
        appended: &Appended,
        done: bool,
    ) -> Option<Appended> {
        let next = next?;
        let EventBody::TurnItemUpdated(item) = &next.event.body else {
            return None;
        };
        if next.event.thread_id != record.event.thread_id
            || next.sequence < record.sequence
            || !mirrors(item)
        {
            return None;
        }
        let mirror = match_item(self.turn_items.get(talia_timeline::item::id(item)), item)?;
        (mirror.offset == appended.offset && mirror.chunk == appended.chunk && mirror.done == done)
            .then_some(mirror)
    }

    /// Encodes events that were pulled together.
    pub fn encode(&mut self, events: Vec<Live>) -> Vec<Out> {
        let mut out = Vec::with_capacity(events.len());
        let mut events = events.into_iter().peekable();
        while let Some(live) = events.next() {
            let occurred_at = live.event.occurred_at;
            let delta = |sequence: i64, target, id: String, appended: Appended| TextDelta {
                kind: "text-delta",
                sequence,
                target,
                id,
                mirror_item_id: None,
                offset: appended.offset,
                chunk: appended.chunk,
                occurred_at,
                updated_at: (appended.updated_at != occurred_at).then_some(appended.updated_at),
                mirror_updated_at: None,
                done: appended.done.then_some(true),
            };
            let encoded = match &live.event.body {
                EventBody::ThreadDeleted(_) => {
                    *self = Self::default();
                    None
                }
                EventBody::MessageUpdated(message) => {
                    match match_message(self.messages.get(&message.id), message) {
                        None => {
                            self.record_message(message);
                            None
                        }
                        Some(found) => {
                            let mirror = self.mirror(
                                &live,
                                events.peek(),
                                |item| {
                                    matches!(item, TurnItem::AssistantMessage(item)
                                        if item.message_id == message.id)
                                },
                                &found,
                                found.done,
                            );
                            self.record_message(message);
                            let id = message.id.to_string();
                            let done = found.done;
                            let message_updated = found.updated_at;
                            let mut delta = delta(live.sequence, "message", id, found);
                            if let Some(mirror) = mirror
                                && let Some(next) = events.next()
                                && let EventBody::TurnItemUpdated(item) = &next.event.body
                            {
                                self.record_item(item);
                                let at = next.event.occurred_at;
                                delta.sequence = next.sequence;
                                delta.mirror_item_id = Some(talia_timeline::item::id(item).clone());
                                delta.occurred_at = at;
                                delta.updated_at =
                                    (message_updated != at).then_some(message_updated);
                                delta.mirror_updated_at = (mirror.updated_at != message_updated)
                                    .then_some(mirror.updated_at);
                                delta.done = done.then_some(true);
                            }
                            Some(delta)
                        }
                    }
                }
                EventBody::PlanUpdated(plan) => {
                    let facts = plan_facts(plan);
                    match match_plan(self.plans.get(facts.id), plan) {
                        None => {
                            self.record_plan(plan);
                            None
                        }
                        Some(found) => {
                            let mirror = self.mirror(
                                &live,
                                events.peek(),
                                |item| {
                                    matches!(item, TurnItem::ProposedPlan(item)
                                        if item.plan_id == *facts.id)
                                },
                                &found,
                                false,
                            );
                            self.record_plan(plan);
                            let mut delta =
                                delta(live.sequence, "plan", facts.id.to_string(), found);
                            delta.updated_at = None;
                            delta.done = None;
                            if let Some(mirror) = mirror
                                && let Some(next) = events.next()
                                && let EventBody::TurnItemUpdated(item) = &next.event.body
                            {
                                self.record_item(item);
                                let at = next.event.occurred_at;
                                delta.sequence = next.sequence;
                                delta.mirror_item_id = Some(talia_timeline::item::id(item).clone());
                                delta.occurred_at = at;
                                delta.mirror_updated_at =
                                    (mirror.updated_at != at).then_some(mirror.updated_at);
                            }
                            Some(delta)
                        }
                    }
                }
                EventBody::TurnItemUpdated(item) => {
                    let id = talia_timeline::item::id(item);
                    let found = match_item(self.turn_items.get(id), item);
                    self.record_item(item);
                    found.map(|found| delta(live.sequence, "turn-item", id.to_string(), found))
                }
                _ => None,
            };
            out.push(match encoded {
                Some(delta) => Out::Delta(Box::new(delta)),
                None => Out::Event(Box::new(live)),
            });
        }
        out
    }
}
