//! `link_request.record`: the card in the timeline, and the message that tells
//! the agent how it ended (`Orchestrator.ts`, `dispatchLinkRequestRecord`). The
//! command has no field for a pairing code, so none can reach an event.

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2LinkRequestStatus as LinkStatus, OrchestrationV2TurnItemLinkRequest as LinkCard,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{CommandHandler, Decide, DispatchError, RecordFilter, cause};
use talia_model::{
    ClientCommand, Command, CommandId, EventBody, EventDraft, InternalCommand, LinkRequestWake,
    RecordField, RunId, Thread, ThreadId, TurnItem,
};
use talia_prims::js;
use talia_rules::{is_active_run, provider_turn_for_run};

pub(crate) const COMMAND: &str = "link_request.record";

pub(crate) struct Card;

/// What asks for the machine that was just linked, with the same access
/// (`askedForLinkedMachine`).
struct Linked<'a> {
    url: Option<&'a str>,
    hint: Option<&'a str>,
    requested_access: Option<&'a talia_contracts::AuthMcpClientAccess>,
    environment: Option<&'a str>,
    label: Option<&'a str>,
}

impl Linked<'_> {
    fn answers(&self, card: &LinkCard) -> bool {
        if card.requested_access.as_ref().and_then(Option::as_ref) != self.requested_access {
            return false;
        }
        if let Some(Some(environment)) = &card.environment_id {
            return Some(environment.as_str()) == self.environment;
        }
        if let Some(Some(url)) = &card.url {
            return Some(url.as_str()) == self.url;
        }
        let normal = |text: Option<&str>| js::to_lower_case(js::trim(text.unwrap_or_default()));
        let hint = normal(card.hint.as_ref().and_then(|hint| hint.as_deref()));
        !hint.is_empty() && hint == normal(self.hint) && hint == normal(self.label)
    }
}

/// The notification starts a turn or follows the one that runs.
fn wake_message(
    command_id: &CommandId,
    thread_id: &ThreadId,
    run_id: &RunId,
    wake: &LinkRequestWake,
) -> Result<Command, serde_json::Error> {
    let mut notification = serde_json::to_value(&wake.notification)?;
    notification["sourceRunId"] = json!(run_id);
    let message = json!({
        "type": "message.dispatch",
        "commandId": command_id,
        "threadId": thread_id,
        "messageId": wake.message_id,
        "text": wake.text,
        "notification": notification,
        "attachments": Value::Array(Vec::new()),
        "dispatchMode": { "type": "queue_after_active" },
        "createdBy": "agent",
        "creationSource": "server",
    });
    serde_json::from_value::<ClientCommand>(message).map(Command::from)
}

fn is_closed(thread: &Thread) -> bool {
    thread.archived_at.is_some() || thread.deleted_at.is_some()
}

#[async_trait]
impl CommandHandler for Card {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let record = match command {
            Command::Internal(internal) => internal.as_ref(),
            _ => return Err(cx.reject(command, "Not a link request record.")),
        };
        let InternalCommand::LinkRequestRecord {
            thread_id,
            run_id,
            node_id,
            turn_item_id,
            url,
            reason,
            environment_id,
            hint,
            requested_access,
            link_status,
            linked_environment_id,
            linked_label,
            linked_access,
            failure,
            answering_turn_item_ids,
            wake,
            ..
        } = record
        else {
            return Err(cx.reject(command, "Not a link request record."));
        };
        let wanted = [
            RecordField::Runs,
            RecordField::Attempts,
            RecordField::ProviderTurns,
            RecordField::TurnItems,
        ];
        let filter = RecordFilter {
            // A Stop leaves its mark while the run still reads as running.
            turn_item_types: Some(vec!["link_request", "run_interrupt_request"]),
            ..RecordFilter::default()
        };
        let records = cx.records(thread_id, &wanted, filter).await?;
        let failed = |why: String| cx.fail(command, cause(why));
        let Some(run) = records.runs.iter().find(|run| &run.id == run_id) else {
            return Err(failed(format!("Run {run_id} was not found.")));
        };
        let cards: Vec<&LinkCard> = { records.turn_items.iter() }
            .filter_map(|item| match item {
                TurnItem::LinkRequest(card) => Some(card.as_ref()),
                _ => None,
            })
            .collect();
        let existing = cards.iter().find(|card| &card.id == turn_item_id).copied();
        if existing.is_some_and(|card| card.run_id.as_ref() != Some(run_id)) {
            return Err(failed(format!(
                "Link request {turn_item_id} belongs to another run."
            )));
        }
        // Only a new card needs a live run and its current root. An answer may
        // come long after the run ended, and its link is already made.
        if existing.is_none() {
            if run.root_node_id.as_ref() != Some(node_id) {
                return Err(failed(format!(
                    "Node {node_id} is not the root of run {run_id}."
                )));
            }
            let stopped = records.turn_items.iter().any(|item| {
                matches!(item, TurnItem::RunInterruptRequest(mark)
                    if mark.status != ItemStatus::Cancelled && mark.run_id.as_ref() == Some(run_id))
            });
            if stopped || !is_active_run(run) {
                return Err(failed(format!("Run {run_id} is not active.")));
            }
        }
        let node = existing.and_then(|card| card.node_id.clone());
        let node = node.unwrap_or_else(|| node_id.clone());
        let now = cx.now();
        let pending = *link_status == LinkStatus::Pending;
        // A card is answered once and stays as it was answered.
        let unchanged = existing.filter(|card| card.link_status != LinkStatus::Pending || pending);
        let is_new_answer = unchanged.is_none();
        let card = match unchanged {
            Some(card) => card.clone(),
            None => {
                let (provider_thread_id, provider_turn_id) = match existing {
                    Some(card) => (
                        card.provider_thread_id.clone(),
                        card.provider_turn_id.clone(),
                    ),
                    None => (
                        run.provider_thread_id.clone(),
                        provider_turn_for_run(&records, run).map(|turn| turn.id.clone()),
                    ),
                };
                let ordinal = match existing {
                    Some(card) => card.ordinal,
                    None => {
                        let next = cx.reads.next_turn_item_ordinal(thread_id).await;
                        next.map_err(|error| DispatchError::Projection {
                            thread_id: thread_id.clone(),
                            cause: Some(cause(error)),
                        })?
                    }
                };
                LinkCard {
                    deferred_work: None,
                    tool_non_execution_kind: None,
                    tool_surface: None,
                    tool_icon: None,
                    tool_source: None,
                    id: turn_item_id.clone(),
                    thread_id: thread_id.clone(),
                    run_id: Some(run_id.clone()),
                    node_id: Some(node.clone()),
                    provider_thread_id,
                    provider_turn_id,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal,
                    status: match link_status {
                        LinkStatus::Pending => ItemStatus::Waiting,
                        LinkStatus::Linked => ItemStatus::Completed,
                        LinkStatus::Failed => ItemStatus::Failed,
                        LinkStatus::Declined | LinkStatus::Cancelled => ItemStatus::Cancelled,
                    },
                    title: Some(match url {
                        Some(url) => url.to_string(),
                        None => "Link an environment".to_owned(),
                    }),
                    started_at: existing.and_then(|card| card.started_at).or(Some(now)),
                    completed_at: (!pending).then_some(now),
                    updated_at: now,
                    r#type: Default::default(),
                    url: url.clone().map(Some),
                    reason: reason.clone(),
                    environment_id: environment_id.clone().map(Some),
                    label: None,
                    hint: hint.clone().map(Some),
                    requested_access: requested_access.map(Some),
                    link_status: *link_status,
                    linked_environment_id: linked_environment_id.clone().map(Some),
                    linked_label: linked_label.clone().map(Some),
                    linked_access: linked_access.map(Some),
                    failure: failure.clone().map(Some),
                }
            }
        };

        let thread = &records.thread;
        let links = is_new_answer && *link_status == LinkStatus::Linked;
        if links && matches!(thread.snoozed_until, Some(Some(_))) {
            let mut awake = thread.clone();
            awake.snoozed_until = Some(None);
            awake.snoozed_at = Some(None);
            awake.updated_at = now;
            let body = EventBody::ThreadUnsnoozed(Box::new(awake));
            let draft = EventDraft::new(thread_id.clone(), now, body);
            cx.emit(draft.instance(thread.provider_instance_id.clone()));
        }
        let ordinal = card.ordinal;
        let body = EventBody::TurnItemUpdated(Box::new(TurnItem::LinkRequest(Box::new(card))));
        let draft = EventDraft::new(thread_id.clone(), now, body)
            .run(run_id.clone())
            .node(node)
            .instance(run.provider_instance_id.clone());
        cx.emit(draft);

        // The link answers older cards that asked for the same. They end
        // without waking anybody: the agent hears of this link.
        if links {
            let linked = Linked {
                url: url.as_ref().map(|url| url.as_str()),
                hint: hint.as_deref(),
                requested_access: requested_access.as_ref(),
                environment: linked_environment_id.as_ref().map(|id| id.as_str()),
                label: linked_label.as_deref(),
            };
            let answering = answering_turn_item_ids.as_deref().unwrap_or_default();
            for older in cards {
                if older.link_status != LinkStatus::Pending
                    || older.ordinal >= ordinal
                    || answering.contains(&older.id)
                    || !linked.answers(older)
                {
                    continue;
                }
                let mut closed = older.clone();
                closed.status = ItemStatus::Cancelled;
                closed.link_status = LinkStatus::Cancelled;
                closed.completed_at = Some(now);
                closed.updated_at = now;
                let (run, node) = (closed.run_id.clone(), closed.node_id.clone());
                let body =
                    EventBody::TurnItemUpdated(Box::new(TurnItem::LinkRequest(Box::new(closed))));
                let mut draft = EventDraft::new(thread_id.clone(), now, body);
                if let Some(run) = run {
                    draft = draft.run(run);
                }
                if let Some(node) = node {
                    draft = draft.node(node);
                }
                cx.emit(draft);
            }
        }
        // Only the answer that closes the card wakes the agent, and never a
        // closed thread.
        match wake {
            Some(wake) if is_new_answer && !is_closed(thread) => {
                let message = wake_message(command.command_id(), thread_id, run_id, wake);
                cx.nested(&message.map_err(|error| cx.fail(command, cause(error)))?)
                    .await
            }
            _ => Ok(()),
        }
    }
}
