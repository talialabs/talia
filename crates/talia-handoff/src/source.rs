//! What the user and the agent of a thread ask for: where it could go, start,
//! cancel, adopt, propose, and what happens when the turn a move waited for
//! ends (`ThreadHandoff.ts`).

use futures_util::{StreamExt, stream};
use serde_json::{Map, Value, json};
use talia_contracts::{
    OrchestrationV2ConversationMessageRole as MessageRole,
    OrchestrationV2HandoffRequestStatus as CardStatus, OrchestrationV2ThreadHandoff as Handoff,
    OrchestrationV2ThreadHandoffVariant0 as Pending,
    OrchestrationV2ThreadHandoffVariant1 as Departing,
    OrchestrationV2ThreadHandoffVariant3 as Failed, OrchestrationV2TurnItemHandoffRequest as Card,
    lit,
};
use talia_contracts_rpc::{
    ThreadHandoffAdoptPayload, ThreadHandoffCancelPayload, ThreadHandoffStartPayload,
};
use talia_kernel::{RecordFilter, may_use_links};
use talia_model::{
    CommandId, InternalCommand, ProjectId, ProviderInstanceId, RecordField, Run, RunStatus,
    ThreadId, Timestamp, TurnItemId,
};
use talia_rules::is_active_run;

use crate::refusal::Refusal;
use crate::service::{Moves, Update, state};

const STILL_FENCED: &str = "This thread arrived over a limited link. Its user here makes it a normal thread before it can move on.";
const SUBAGENTS_STILL_WORK: &str = "Background subagents are still working in this thread. Move it once they finish, or stop them and move it: it brings their reports and, where it can, the files they changed so far.";
const BUSY: &str = "The thread is running a turn. Stop it, then move it.";
const ANSWERED: &str = "This request to move the thread was already answered.";
const NOT_FOUND: &str = "The thread was not found.";

/// The runs a move waits for, or is refused because of.
fn blocks(run: &Run) -> bool {
    matches!(
        run.status,
        RunStatus::Preparing
            | RunStatus::Queued
            | RunStatus::Starting
            | RunStatus::Running
            | RunStatus::Waiting
    )
}

fn parsed(at: &str) -> Option<Timestamp> {
    serde_json::from_value(json!(at)).ok()
}

/// A new id without dashes, as upstream makes one.
fn bare(uuid: impl ToString) -> String {
    uuid.to_string().replace('-', "")
}

impl Moves {
    /// Background subagents outlive their turn and still change the checkout a
    /// move would pack.
    pub async fn subagents_still_work(&self, thread_id: &ThreadId) -> bool {
        let shells = self.services.shells.get();
        let Ok(shells) = shells.thread_shells(std::slice::from_ref(thread_id)).await else {
            return false;
        };
        shells.first().is_some_and(|shell| {
            shell.pending_background_tasks.iter().any(|task| {
                matches!(
                    task,
                    talia_contracts::OrchestrationV2PendingBackgroundTask::Subagent(_)
                )
            })
        })
    }

    async fn open(&self, thread_id: &ThreadId) -> Result<talia_model::Thread, Refusal> {
        let records = self.records(thread_id, &[], RecordFilter::default()).await;
        let records = records.map_err(|_| Refusal::not_found(NOT_FOUND))?;
        Ok(records.thread)
    }

    /// What may not be moved, whoever asks.
    fn may_move(thread: &talia_model::Thread) -> Result<(), Refusal> {
        if thread.archived_at.is_some() {
            return Err(Refusal::refused("Unarchive the thread to move it."));
        }
        // Moving on over a broader link would shed the limit it arrived with.
        if may_use_links(thread).is_err() {
            return Err(Refusal::refused(STILL_FENCED));
        }
        match state(thread) {
            Some(state @ ("pending" | "departing" | "departed")) => Err(Refusal::refused(format!(
                "This thread's move is already {state}."
            ))),
            _ => Ok(()),
        }
    }

    /// Where the thread could go (`threadHandoff.options`).
    pub async fn options(&self, thread_id: &ThreadId) -> Result<Value, Refusal> {
        let records = self.records(thread_id, &[], RecordFilter::default()).await;
        let records = records.map_err(|error| Refusal::no_thread(thread_id.as_str(), &error))?;
        let thread = records.thread;
        let listed = self.linked()?.list().await;
        let listed = listed.map_err(|failure| Refusal::failed(failure.message))?;
        let cwd = match &thread.worktree_path {
            Some(path) => Some(path.as_str().to_owned()),
            None => {
                let projects = self.services.projects.get();
                let root = projects.workspace_root(&thread.project_id).await;
                root.ok().flatten()
            }
        };
        // The move would refuse it once accepted, so no destination is offered.
        let not_git = match &cwd {
            Some(cwd) => !self.can_pack(cwd).await,
            None => false,
        };
        let scratch = match self.services.scratch.get() {
            Some(scratch) if not_git && thread.worktree_path.is_some() => {
                scratch.is_scratch_project(&thread.project_id).await
            }
            _ => false,
        };
        let options = stream::iter(listed).map(|link| {
            let thread = &thread;
            async move {
                let mut option = Map::new();
                option.insert("environmentId".into(), link["environmentId"].clone());
                option.insert("label".into(), link["label"].clone());
                let status = link["status"].as_str().unwrap_or_default();
                let read_only = link["access"] == json!("read-only");
                let none = |reason: &str| (Value::Null, json!(reason), None);
                let (project_id, reason, choices) = if status != "reachable" || read_only {
                    none(match status {
                        "expired" => "The link expired.",
                        "reachable" => {
                            "This link is read-only, so nothing can be moved over it."
                        }
                        _ => "Not answering right now.",
                    })
                } else if scratch {
                    (Value::Null, Value::Null, None)
                } else if not_git {
                    none("This thread's folder is not a Git repository with a commit, so it cannot move.")
                } else {
                    let environment = link["environmentId"].as_str().unwrap_or_default();
                    match self.same_project(thread, environment).await {
                        Ok(found) => (
                            json!(found.project_id),
                            json!(found.reason),
                            Some((found.reason.is_some(), found.choices)),
                        ),
                        Err(error) => none(&error.message),
                    }
                };
                option.insert("projectId".into(), project_id);
                option.insert("reason".into(), reason);
                if let Some((true, choices)) = choices {
                    option.insert("projectSelectionRequired".into(), json!(true));
                    if let Some(choices) = choices {
                        let choices: Vec<Value> = choices
                            .into_iter()
                            .map(|choice| {
                                json!({
                                    "id": choice.id,
                                    "title": choice.title,
                                    "workspaceRoot": choice.workspace_root,
                                })
                            })
                            .collect();
                        option.insert("projectChoices".into(), Value::Array(choices));
                    }
                }
                Value::Object(option)
            }
        });
        let options: Vec<Value> = options.buffered(4).collect().await;
        Ok(json!({ "options": options, "scratch": scratch }))
    }

    async fn record(
        &self,
        card: &Card,
        status: CardStatus,
        continuation_prompt: Option<String>,
    ) -> Result<(), Refusal> {
        let (Some(run_id), Some(node_id)) = (card.run_id.clone(), card.node_id.clone()) else {
            return Ok(());
        };
        let status_name = serde_json::to_value(status).unwrap_or_default();
        let id = format!(
            "handoff-request:{}:{}",
            card.id,
            status_name.as_str().unwrap_or_default()
        );
        let command_id = CommandId::new(id).map_err(|error| Refusal::refused(error.to_string()))?;
        self.dispatch(InternalCommand::HandoffRequestRecord {
            command_id,
            thread_id: card.thread_id.clone(),
            run_id,
            node_id,
            turn_item_id: card.id.clone(),
            environment_id: card.environment_id.clone().flatten(),
            label: card.label.clone().flatten(),
            project_id: card.project_id.clone().flatten(),
            continuation_prompt,
            handoff_status: status,
        })
        .await
        .map(|_| ())
    }

    fn kept_prompt(card: &Card) -> Option<String> {
        card.continuation_prompt.clone().flatten()
    }

    /// Ends requests still open, which a newer request or a move by other means
    /// replaces.
    async fn close_open_requests(&self, thread_id: &ThreadId) -> Result<(), Refusal> {
        for card in self.request_cards(thread_id).await? {
            if card.handoff_status == CardStatus::Pending {
                let prompt = Self::kept_prompt(&card);
                self.record(&card, CardStatus::Cancelled, prompt).await?;
            }
        }
        Ok(())
    }

    async fn pending_card(
        &self,
        thread_id: &ThreadId,
        turn_item_id: &TurnItemId,
    ) -> Result<Card, Refusal> {
        let cards = self.request_cards(thread_id).await?;
        cards
            .into_iter()
            .find(|card| card.id == *turn_item_id && card.handoff_status == CardStatus::Pending)
            .ok_or_else(|| Refusal::refused(ANSWERED))
    }

    /// `t3_thread_handoff`: asks the user, in a card of the calling thread.
    pub async fn propose(
        &self,
        thread_id: &ThreadId,
        instance_id: &ProviderInstanceId,
        arguments: &Map<String, Value>,
    ) -> Result<Value, Refusal> {
        let filter = RecordFilter {
            message_roles: Some(Vec::new()),
            ..RecordFilter::default()
        };
        let records = self
            .records(thread_id, &[RecordField::Runs], filter)
            .await
            .map_err(|_| Refusal::not_found(NOT_FOUND))?;
        Self::may_move(&records.thread)?;
        // The card belongs to the turn that asks, as a link request does.
        let run = records
            .runs
            .iter()
            .filter(|run| is_active_run(run))
            .max_by_key(|run| run.ordinal);
        let asks = run
            .filter(|run| run.provider_instance_id == *instance_id)
            .and_then(|run| Some((run.id.clone(), run.root_node_id.clone()?)));
        let Some((run_id, node_id)) = asks else {
            return Err(Refusal::refused(
                "Asking to move a thread requires an active run of that thread's own agent.",
            ));
        };
        let text = |name: &str| arguments.get(name).and_then(Value::as_str);
        let environment = text("environmentId");
        let mut label = None;
        if let Some(environment) = environment {
            let link = self.linked()?.find(environment).await;
            label = link.ok().flatten().map(|link| link.label);
        }
        let project = environment.and(text("projectId"));
        self.close_open_requests(thread_id).await?;
        let uuid = bare(self.services.env.get().uuids.v4());
        let id = format!("turn-item:handoff-request:{uuid}");
        let turn_item_id =
            TurnItemId::new(id.clone()).map_err(|error| Refusal::refused(error.to_string()))?;
        let command_id = CommandId::new(format!("handoff-request:{id}:pending"))
            .map_err(|error| Refusal::refused(error.to_string()))?;
        let environment_id = environment
            .map(|id| {
                id.try_into()
                    .map_err(|_| Refusal::refused("That environment is not linked."))
            })
            .transpose()?;
        let project_id = project.and_then(|id| ProjectId::new(id).ok());
        self.dispatch(InternalCommand::HandoffRequestRecord {
            command_id,
            thread_id: thread_id.clone(),
            run_id,
            node_id,
            turn_item_id,
            environment_id,
            label: label.clone(),
            project_id,
            continuation_prompt: text("continuationPrompt").map(str::to_owned),
            handoff_status: CardStatus::Pending,
        })
        .await?;
        let to = label
            .as_ref()
            .map(|label| format!(" to {label}"))
            .unwrap_or_default();
        Ok(json!({
            "state": "proposed",
            "environmentId": environment,
            "label": label,
            "message": format!(
                "The user was asked to confirm the move{to} in a card. End your turn: the thread moves if they accept and stays here if they decline. Do not ask again."
            ),
        }))
    }

    /// `threadHandoff.start`. Once the move starts it is the server's, even if
    /// the client stops waiting.
    pub async fn start(&self, input: ThreadHandoffStartPayload) -> Result<Handoff, Refusal> {
        let thread_id = input.thread_id;
        let records = self
            .records(&thread_id, &[RecordField::Runs], RecordFilter::default())
            .await
            .map_err(|_| Refusal::not_found(NOT_FOUND))?;
        let thread = records.thread;
        Self::may_move(&thread)?;
        let current = state(&thread);
        let request = match input.turn_item_id.flatten() {
            Some(id) => Some(self.pending_card(&thread_id, &id).await?),
            None => None,
        };
        let environment = input.environment_id.as_str();
        let links = self.linked()?.list().await.unwrap_or_default();
        let link = links
            .iter()
            .find(|link| link["environmentId"].as_str() == Some(environment));
        let Some(label) = link.and_then(|link| link["label"].as_str()) else {
            return Err(Refusal::refused("That environment is not linked."));
        };
        let label = label.to_owned();
        // The project the agent named holds only for the machine it suggested.
        let hint = input.project_id.flatten().or_else(|| {
            let card = request.as_ref()?;
            let suggested = card.environment_id.clone().flatten()?;
            (suggested == input.environment_id)
                .then(|| card.project_id.clone().flatten())
                .flatten()
        });
        // Resolved once and kept, so a restart mid-move lands in the same project.
        let project_id = self.destination(&thread, environment, hint).await?;
        let uuid = bare(self.services.env.get().uuids.v4());
        let handoff_id = uuid
            .as_str()
            .try_into()
            .map_err(|_| Refusal::failed("No id for the move."))?;
        let busy = records.runs.iter().any(blocks);
        let continuation_prompt = request
            .as_ref()
            .and_then(|card| card.continuation_prompt.clone());
        let accept = request.map(|card| card.id);
        let environment_id = input.environment_id;
        let moves = self.clone();
        let work = async move {
            if busy {
                // The agent that asked is still in its turn; anything else the
                // user stops first.
                let Some(accept) = accept else {
                    return Err(Refusal::refused(BUSY));
                };
                let accepted_at = serde_json::to_value(moves.services.env.get().now());
                let accepted_at = accepted_at
                    .ok()
                    .and_then(|it| it.as_str().map(str::to_owned));
                let pending = Handoff::Variant0(Pending {
                    state: lit::Pending,
                    handoff_id,
                    environment_id,
                    label,
                    project_id: Some(project_id),
                    continuation_prompt,
                    accepted_at: Some(accepted_at),
                });
                moves
                    .set_handoff(Update {
                        thread_id: &thread_id,
                        expected: current,
                        handoff: Some(pending),
                        step: "pending",
                        clearing: None,
                        accept_request_id: Some(accept),
                    })
                    .await?;
                // The turn may have ended while the other machine was asked.
                moves.settle(&thread_id).await;
                let settled = moves.open(&thread_id).await?;
                return settled.handoff.flatten().ok_or_else(|| {
                    Refusal::refused("A message sent in the meantime keeps this thread here.")
                });
            }
            if moves.subagents_still_work(&thread_id).await {
                return Err(Refusal::refused(SUBAGENTS_STILL_WORK));
            }
            let moving = Handoff::Variant1(Box::new(Departing {
                state: lit::Departing,
                handoff_id,
                environment_id,
                label,
                project_id: Some(project_id),
                continuation_prompt,
                confirming_import: None,
                sent_bundle: None,
                sent_scratch: None,
            }));
            let asked = accept.is_some();
            moves
                .set_handoff(Update {
                    thread_id: &thread_id,
                    expected: current,
                    handoff: Some(moving.clone()),
                    step: "departing",
                    clearing: None,
                    accept_request_id: accept,
                })
                .await?;
            if !asked && let Err(error) = moves.close_open_requests(&thread_id).await {
                tracing::warn!(%thread_id, %error, "an open move request stayed open");
            }
            Ok(moves.depart(&thread_id).await?.unwrap_or(moving))
        };
        let done = self.tasks.spawn(work).await;
        done.map_err(|_| Refusal::failed("The move was interrupted."))?
    }

    /// `threadHandoff.cancel`: declines a request, or lifts a move that waits
    /// or failed.
    pub async fn cancel(&self, input: ThreadHandoffCancelPayload) -> Result<(), Refusal> {
        let thread_id = input.thread_id;
        if let Some(id) = input.turn_item_id.flatten() {
            let card = self.pending_card(&thread_id, &id).await?;
            let prompt = Self::kept_prompt(&card);
            return self.record(&card, CardStatus::Declined, prompt).await;
        }
        let thread = self.open(&thread_id).await?;
        let named = input.handoff_id.flatten();
        let (handoff_id, expected, step) = match thread.handoff.as_ref().and_then(Option::as_ref) {
            Some(Handoff::Variant0(it)) => (&it.handoff_id, "pending", "cancel"),
            Some(Handoff::Variant3(it)) => (&it.handoff_id, "failed", "dismiss"),
            _ => return Err(Refusal::refused("This thread has no move to cancel.")),
        };
        if named.is_some_and(|named| named != *handoff_id) {
            return Err(Refusal::refused("This thread has no move to cancel."));
        }
        self.set_handoff(Update {
            thread_id: &thread_id,
            expected: Some(expected),
            handoff: None,
            step,
            clearing: Some(handoff_id.as_str()),
            accept_request_id: None,
        })
        .await
    }

    /// `threadHandoff.adopt`: a moved thread becomes a normal one here.
    pub async fn adopt(&self, input: ThreadHandoffAdoptPayload) -> Result<(), Refusal> {
        let thread = self.open(&input.thread_id).await?;
        let moved = thread.id.as_str().starts_with("thread:import:");
        if !moved || !matches!(thread.link_origin, Some(Some(_))) {
            return Err(Refusal::refused(
                "This thread was not moved here from a linked environment.",
            ));
        }
        let command_id = CommandId::new(format!("command:handoff:{}:adopt", thread.id))
            .map_err(|error| Refusal::refused(error.to_string()))?;
        self.dispatch(InternalCommand::ThreadLinkOriginAdopt {
            command_id,
            thread_id: input.thread_id,
        })
        .await
        .map(|_| ())
    }

    /// A pending move whose turn ended departs. `None` when it stays as it is.
    async fn end_wait(&self, thread_id: &ThreadId, waiting: Pending) -> Result<(), Refusal> {
        let filter = RecordFilter {
            message_roles: Some(vec!["user"]),
            ..RecordFilter::default()
        };
        let records = self
            .records(
                thread_id,
                &[RecordField::Runs, RecordField::Messages],
                filter,
            )
            .await
            .map_err(|_| Refusal::not_found(NOT_FOUND))?;
        if records.runs.iter().any(is_active_run) {
            return Ok(());
        }
        // Someone wrote after the user accepted, steered into the turn or
        // queued after it: new instructions win.
        let accepted = waiting.accepted_at.clone().flatten();
        let asked = accepted
            .as_deref()
            .and_then(parsed)
            .or_else(|| records.runs.last().map(|run| run.requested_at));
        let written_since = records.messages.iter().any(|message| {
            message.role == MessageRole::User
                && asked.is_some_and(|asked| message.created_at > asked)
        });
        let queued = records
            .runs
            .iter()
            .any(|run| run.status == RunStatus::Queued);
        if written_since || queued {
            return self
                .set_handoff(Update {
                    thread_id,
                    expected: Some("pending"),
                    handoff: None,
                    step: "cancel-by-user",
                    clearing: Some(waiting.handoff_id.as_str()),
                    accept_request_id: None,
                })
                .await;
        }
        if self.subagents_still_work(thread_id).await {
            let failed = Failed {
                state: lit::Failed,
                handoff_id: waiting.handoff_id,
                environment_id: waiting.environment_id,
                label: waiting.label,
                last_error: SUBAGENTS_STILL_WORK.to_owned(),
            };
            return self.fail_move(thread_id, "pending", failed).await;
        }
        let moving = Departing {
            state: lit::Departing,
            handoff_id: waiting.handoff_id,
            environment_id: waiting.environment_id,
            label: waiting.label,
            project_id: waiting.project_id.filter(Option::is_some),
            continuation_prompt: waiting.continuation_prompt,
            confirming_import: None,
            sent_bundle: None,
            sent_scratch: None,
        };
        self.set_handoff(Update {
            thread_id,
            expected: Some("pending"),
            handoff: Some(Handoff::Variant1(Box::new(moving))),
            step: "departing",
            clearing: None,
            accept_request_id: None,
        })
        .await
    }

    async fn try_settle(&self, thread_id: &ThreadId) -> Result<(), Refusal> {
        // Every ended turn settles its thread; history is read only for a move
        // that waits.
        let thread = self.open(thread_id).await?;
        match thread.handoff.flatten() {
            None => return Ok(()),
            Some(Handoff::Variant0(waiting)) => self.end_wait(thread_id, waiting).await?,
            Some(_) => {}
        }
        if state(&self.open(thread_id).await?) == Some("departing") {
            self.depart(thread_id).await?;
        }
        Ok(())
    }

    /// Takes a thread's move on as far as it can go now.
    pub async fn settle(&self, thread_id: &ThreadId) {
        if let Err(error) = self.try_settle(thread_id).await {
            tracing::warn!(%thread_id, %error, "a move was not taken on");
        }
    }
}
