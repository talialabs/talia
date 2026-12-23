//! The receiving side of a move (`HandoffImport.ts`, `ThreadImportService.ts`):
//! the pending upload, the workspace it is put into, and the thread created
//! for it. Ids derive from the source thread and the handoff, so an import sent
//! twice answers with the thread of the first.

use std::fmt::Write as _;
use std::path::PathBuf;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_git::SubmoduleMode;
use talia_kernel::{
    AgentToolFailure, DispatchOptions, ReadError, RecordFilter, ThreadImport, ThreadMoves, Write,
};
use talia_model::{
    ClientCommand, Command, Event, EventBody, EventDraft, EventId, Message, ProjectId,
    ProviderInstanceId, RecordField, Thread, ThreadId, Timestamp, TurnItem,
};

use crate::depart::UPLOAD_OWNER_REFUSAL;
use crate::git::ApplyRequest;
use crate::service::{Moves, locked};

const PREFIX: &str = "thread-import:v1";
/// A signed upload address lives ten minutes and a stored upload a day.
const OWNED_FOR_MILLIS: i64 = (24 * 60 + 10) * 60 * 1000;

fn invalid(message: impl Into<String>) -> AgentToolFailure {
    AgentToolFailure {
        code: "invalid_request",
        message: message.into(),
    }
}

fn failed(message: impl Into<String>) -> AgentToolFailure {
    AgentToolFailure {
        code: "orchestration_error",
        message: message.into(),
    }
}

fn unwritten() -> AgentToolFailure {
    failed("The thread could not be imported.")
}

/// An outcome the sender does not take as final: it asks again, also after the
/// restart.
fn stopping() -> AgentToolFailure {
    failed("This environment is stopping.")
}

/// The thread an import of this source creates, the same on every retry.
pub(crate) fn imported_thread_id(
    environment_id: &str,
    thread_id: &str,
    handoff_id: &str,
) -> String {
    let digest = Sha256::digest(format!("{environment_id}\n{thread_id}\n{handoff_id}"));
    let mut id = "thread:import:".to_owned();
    for byte in digest.iter().take(16) {
        // Writing to a `String` does not fail.
        let _ = write!(id, "{byte:02x}");
    }
    id
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    environment_id: String,
    thread_id: String,
    handoff_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bundle {
    pub attachment_id: String,
    pub branch: Option<String>,
    pub tip: String,
    pub snapshot: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct SubagentBranch {
    pub branch: String,
    pub commit: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    role: String,
    text: String,
    created_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Arguments {
    source: Source,
    project_id: Option<String>,
    scratch: Option<String>,
    title: String,
    model_selection: Value,
    bundle: Option<Bundle>,
    subagent_branches: Option<Vec<SubagentBranch>>,
    messages: Vec<Said>,
    continuation_prompt: Option<String>,
    group: Option<Value>,
    branch: Option<String>,
    worktree_path: Option<String>,
}

/// What a person reads of private work whose repository was not named.
const UNNAMED_PRIVATE_NOTICE: &str = "The handed-off work is of a private repository that the other machine did not name in a readable way. Its branches here are noted as private, so a push of them is refused until their `pushRemote` says where they may go.";

/// What to tell the person about how the work arrived.
fn arrival_notice(applied: &crate::git::Applied) -> Option<String> {
    let private = applied
        .unnamed_private
        .then(|| UNNAMED_PRIVATE_NOTICE.to_owned());
    let said: Vec<String> = private
        .into_iter()
        .chain(crate::git::notice(&applied.as_stored))
        .collect();
    Some(said.join("\n\n")).filter(|said| !said.is_empty())
}

/// How a workspace made for a thread that then was not written is taken back.
enum Undo {
    Folder(PathBuf),
    Checkout(Box<crate::git::Applied>),
}

struct Workspace {
    path: String,
    branch: Option<String>,
    /// What to tell the person about how the files arrived.
    notice: Option<String>,
    undo: Undo,
    /// Spent only once the thread is written.
    upload: String,
}

impl Moves {
    pub async fn prepare(&self, owner: &str, upload: &Value) -> Result<Value, AgentToolFailure> {
        let prepared = self.services.uploads.get().create_url(upload).await;
        let prepared = prepared.map_err(|error| failed(error.to_string()))?;
        if let Some(id) = prepared["attachmentId"].as_str() {
            let now = self.services.env.get().now().epoch_millis();
            let mut owners = locked(&self.owners);
            owners.retain(|_, (_, made)| now - *made < OWNED_FOR_MILLIS);
            owners.insert(id.to_owned(), (owner.to_owned(), now));
        }
        Ok(prepared)
    }

    /// The `worktreeSubmodules` setting of a project here, its own or the
    /// general one.
    fn submodules_of(&self, project_id: Option<&str>) -> Option<SubmoduleMode> {
        let settings = self.services.settings.get()?.current();
        let mut overrides = settings.project_settings_overrides.iter();
        let own = overrides.find(|(id, _)| Some(id.as_str()) == project_id);
        let mode = own.and_then(|(_, own)| own.worktree_submodules);
        let mode = mode.or(settings.worktree_submodules)?;
        SubmoduleMode::from_wire(mode.as_str())
    }

    fn owns(&self, attachment_id: &str, owner: &str) -> bool {
        let now = self.services.env.get().now().epoch_millis();
        locked(&self.owners)
            .get(attachment_id)
            .is_some_and(|(by, made)| by == owner && now - *made < OWNED_FOR_MILLIS)
    }

    /// Deletes a pending upload and forgets whose it was.
    pub async fn spend(&self, attachment_id: &str) {
        self.services.uploads.get().delete(attachment_id).await;
        locked(&self.owners).remove(attachment_id);
    }

    pub async fn discard(&self, owner: &str, attachment_id: &str) -> Result<(), AgentToolFailure> {
        if !self.owns(attachment_id, owner) {
            return Err(invalid(
                "Only the caller that prepared a pending upload can discard it.",
            ));
        }
        self.spend(attachment_id).await;
        Ok(())
    }

    /// The stored file of an upload `owner` made.
    async fn upload_of(
        &self,
        attachment_id: &str,
        owner: &str,
    ) -> Result<PathBuf, AgentToolFailure> {
        let uploads = self.services.uploads.get();
        if !uploads.is_pending(attachment_id) {
            return Err(invalid(
                "The file must be a pending upload from t3_attachment_prepare_upload.",
            ));
        }
        if !self.owns(attachment_id, owner) {
            return Err(invalid(UPLOAD_OWNER_REFUSAL));
        }
        let path = uploads.path(attachment_id).await;
        path.ok_or_else(|| invalid("The upload was not found. Upload it again."))
    }

    async fn scratch_workspace(
        &self,
        project_id: &ProjectId,
        thread_id: &ThreadId,
        title: &str,
        archive: &str,
        owner: &str,
    ) -> Result<Workspace, AgentToolFailure> {
        let file = self.upload_of(archive, owner).await?;
        let made = async {
            let folders = self.services.scratch.get();
            let folders =
                folders.ok_or_else(|| invalid("Could not create a No project folder."))?;
            let folder = folders
                .folder_for_thread(project_id, thread_id, title)
                .await;
            let folder = folder.map_err(|error| invalid(error.to_string()))?;
            let folder = folder.ok_or_else(|| invalid("Could not create a No project folder."))?;
            if let Err(failure) = crate::scratch::unpack(file, PathBuf::from(&folder)).await {
                remove_folder(PathBuf::from(&folder)).await;
                return Err(failure);
            }
            Ok(folder)
        };
        match made.await {
            Ok(folder) => Ok(Workspace {
                path: folder.clone(),
                branch: None,
                notice: None,
                undo: Undo::Folder(PathBuf::from(folder)),
                upload: archive.to_owned(),
            }),
            Err(failure) => {
                self.spend(archive).await;
                Err(failure)
            }
        }
    }

    async fn checkout_workspace(
        &self,
        repo_root: &str,
        arguments: &Arguments,
        bundle: &Bundle,
        import: &ThreadImport,
    ) -> Result<Workspace, AgentToolFailure> {
        let file = self
            .upload_of(&bundle.attachment_id, &import.upload_owner)
            .await?;
        let applied = self
            .apply(ApplyRequest {
                repo_root,
                handoff_id: &arguments.source.handoff_id,
                bundle_path: &file,
                bundle,
                extras: arguments.subagent_branches.as_deref().unwrap_or_default(),
                submodules: self.submodules_of(arguments.project_id.as_deref()),
                fenced: fenced(&import.link_origin),
                stop: &self.stopping,
            })
            .await;
        match applied {
            Ok(applied) => Ok(Workspace {
                path: applied.worktree_path.clone(),
                branch: applied.branch.clone(),
                notice: arrival_notice(&applied),
                undo: Undo::Checkout(Box::new(applied)),
                upload: bundle.attachment_id.clone(),
            }),
            Err(error) => {
                self.spend(&bundle.attachment_id).await;
                Err(invalid(error.message))
            }
        }
    }

    async fn undo(&self, workspace: Workspace) {
        match workspace.undo {
            Undo::Folder(folder) => remove_folder(folder).await,
            Undo::Checkout(applied) => self.unapply(*applied).await,
        }
    }

    /// The thread an earlier attempt of this import made.
    async fn landed(&self, thread_id: &ThreadId) -> Result<Option<Thread>, AgentToolFailure> {
        let records = self.records(thread_id, &[], RecordFilter::default()).await;
        match records {
            Ok(records) if records.thread.deleted_at.is_some() => Err(unwritten()),
            Ok(records) => Ok(Some(records.thread)),
            Err(ReadError::NotFound(_)) => Ok(None),
            Err(_) => Err(unwritten()),
        }
    }

    fn event(
        &self,
        id: String,
        thread_id: &ThreadId,
        at: Timestamp,
        body: EventBody,
    ) -> Result<Event, AgentToolFailure> {
        let id = EventId::new(id).map_err(|_| unwritten())?;
        Ok(Event {
            id,
            draft: EventDraft::new(thread_id.clone(), at, body),
        })
    }

    /// The imported conversation: run-less messages and their timeline rows.
    fn history(
        &self,
        thread_id: &ThreadId,
        messages: &[Said],
    ) -> Result<Vec<Event>, AgentToolFailure> {
        let mut events = Vec::with_capacity(messages.len() * 2);
        for (index, said) in messages.iter().enumerate() {
            let suffix = format!("{index:06}");
            let message_id = format!("{thread_id}:{suffix}");
            let item_id = format!("{PREFIX}:turn-item:{thread_id}:{suffix}");
            let at = Timestamp::parse(&said.created_at)
                .map_err(|_| invalid("Every message needs a createdAt that is a date."))?;
            let mut item = json!({
                "id": item_id,
                "threadId": thread_id,
                "runId": null,
                "nodeId": null,
                "providerThreadId": null,
                "providerTurnId": null,
                "nativeItemRef": null,
                "parentItemId": null,
                "ordinal": index + 1,
                "status": "completed",
                "title": null,
                "startedAt": at,
                "completedAt": at,
                "updatedAt": at,
            });
            let user = said.role == "user";
            if said.role == "reasoning" {
                item["type"] = json!("reasoning");
                item["text"] = json!(said.text);
                item["streaming"] = json!(false);
            } else {
                let message = json!({
                    "createdBy": if user { "user" } else { "agent" },
                    "creationSource": "server",
                    "id": message_id,
                    "threadId": thread_id,
                    "runId": null,
                    "nodeId": null,
                    "role": said.role,
                    "text": said.text,
                    "attachments": [],
                    "streaming": false,
                    "createdAt": at,
                    "updatedAt": at,
                });
                let message: Message = serde_json::from_value(message).map_err(|_| unwritten())?;
                let id = format!("{PREFIX}:message:{thread_id}:{suffix}");
                let body = EventBody::MessageUpdated(Box::new(message));
                events.push(self.event(id, thread_id, at, body)?);
                item["messageId"] = json!(message_id);
                item["text"] = json!(said.text);
                if user {
                    item["type"] = json!("user_message");
                    item["createdBy"] = json!("user");
                    item["creationSource"] = json!("server");
                    item["inputIntent"] = json!("turn_start");
                    item["attachments"] = json!([]);
                } else {
                    item["type"] = json!("assistant_message");
                    item["streaming"] = json!(false);
                }
            }
            let item: TurnItem = serde_json::from_value(item).map_err(|_| unwritten())?;
            let body = EventBody::TurnItemUpdated(Box::new(item));
            events.push(self.event(item_id, thread_id, at, body)?);
        }
        Ok(events)
    }

    /// The events that create the thread.
    fn created(
        &self,
        thread_id: &ThreadId,
        project_id: &ProjectId,
        arguments: &Arguments,
        import: &ThreadImport,
        workspace: Option<&Workspace>,
    ) -> Result<Vec<Event>, AgentToolFailure> {
        let now = self.services.env.get().now();
        let instance = arguments.model_selection["instanceId"].clone();
        let (branch, worktree_path) = match workspace {
            Some(workspace) => (workspace.branch.clone(), Some(workspace.path.clone())),
            None => (arguments.branch.clone(), arguments.worktree_path.clone()),
        };
        let mut thread = json!({
            "createdBy": "agent",
            "creationSource": "mcp",
            "id": thread_id,
            "projectId": project_id,
            "title": arguments.title,
            "providerInstanceId": instance,
            "modelSelection": arguments.model_selection,
            "runtimeMode": import.runtime_mode,
            "interactionMode": import.interaction_mode,
            "branch": branch,
            "worktreePath": worktree_path,
            "linkedPullRequest": null,
            "branchPullRequest": null,
            "activeProviderThreadId": null,
            "historyOrigin": "v1_import",
            "lineage": {
                "parentThreadId": null,
                "relationshipToParent": null,
                "rootThreadId": thread_id,
            },
            "forkedFrom": null,
            "createdAt": now,
            "updatedAt": now,
            "archivedAt": null,
            "settledOverride": null,
            "settledAt": null,
            "unsettledAt": null,
            "snoozedUntil": null,
            "snoozedAt": null,
            "pinnedAt": null,
            "pinOrderKey": null,
            "activeOrderKey": null,
            "lastVisitedAt": null,
            "deletedAt": null,
        });
        // A moved thread keeps its group only where Thread groups is on.
        if import.thread_groups
            && let Some(group) = &arguments.group
        {
            thread["group"] = group.clone();
        }
        let carried = arguments.subagent_branches.as_deref().unwrap_or_default();
        if workspace.is_some() && !carried.is_empty() {
            let branches: Vec<&str> = carried.iter().map(|it| it.branch.as_str()).collect();
            thread["movedSubagentBranches"] = json!(branches);
        }
        if !import.link_origin.is_null() {
            thread["linkOrigin"] = import.link_origin.clone();
        }
        let thread: Thread = serde_json::from_value(thread)
            .map_err(|error| invalid(format!("The thread cannot be created: {error}")))?;
        let instance = ProviderInstanceId::new(instance.as_str().unwrap_or_default())
            .map_err(|_| unwritten())?;
        let id = format!("{PREFIX}:thread:{thread_id}:created");
        let body = EventBody::ThreadCreated(Box::new(thread));
        let mut created = self.event(id, thread_id, now, body)?;
        created.draft.provider_instance_id = Some(instance);
        let mut events = vec![created];
        let mut messages = arguments.messages.clone();
        // The last message above the line that says the thread moved, where both
        // the person and the agent read it. The app does not show the text of
        // the continuation prompt.
        if let Some(notice) = workspace.and_then(|it| it.notice.clone()) {
            messages.push(Said {
                role: "assistant".to_owned(),
                text: notice,
                created_at: now.to_string(),
            });
        }
        events.extend(self.history(thread_id, &messages)?);
        Ok(events)
    }

    /// Sends the continuation prompt once; a retry replays the same command.
    async fn start_continuation(
        &self,
        thread_id: &ThreadId,
        arguments: &Arguments,
        import: &ThreadImport,
    ) -> Option<String> {
        let prompt = arguments.continuation_prompt.as_ref()?;
        let message_id = format!("{thread_id}:continue");
        let message = json!({
            "type": "message.dispatch",
            "commandId": format!("command:thread-import:{thread_id}:continue"),
            "threadId": thread_id,
            "messageId": message_id,
            // Names where the thread came from; clients draw this message as
            // the move's divider.
            "linkedSender": {
                "environmentId": arguments.source.environment_id,
                "threadId": arguments.source.thread_id,
                "title": arguments.title,
            },
            "text": prompt,
            "attachments": [],
            "modelSelection": arguments.model_selection,
            "dispatchMode": { "type": "start_immediately" },
            "createdBy": "agent",
            "creationSource": "mcp",
        });
        let sent = async {
            let command = serde_json::from_value::<ClientCommand>(message)
                .map_err(|error| error.to_string())?;
            // The user here may have raised the thread's modes since.
            let options = DispatchOptions {
                mode_limit: Some((import.runtime_mode, import.interaction_mode)),
                ..DispatchOptions::default()
            };
            let dispatcher = self.services.dispatcher.get();
            dispatcher
                .dispatch(Command::from(command), options)
                .await
                .map_err(|error| error.to_string())?;
            let filter = RecordFilter {
                message_roles: Some(Vec::new()),
                ..RecordFilter::default()
            };
            let records = self.records(thread_id, &[RecordField::Runs], filter).await;
            let records = records.map_err(|error| error.to_string())?;
            let run = records
                .runs
                .iter()
                .find(|run| run.user_message_id.as_str() == message_id);
            Ok::<_, String>(run.map(|run| run.id.to_string()))
        };
        // The thread exists. The import is confirmed even if its first run
        // could not start.
        sent.await.unwrap_or_else(|error| {
            tracing::warn!(%thread_id, %error, "a moved thread did not start");
            None
        })
    }

    async fn take_in(&self, import: ThreadImport) -> Result<Value, AgentToolFailure> {
        let arguments =
            serde_json::from_value::<Arguments>(Value::Object(import.arguments.clone()))
                .map_err(|error| invalid(format!("Invalid import: {error}")))?;
        let source = &arguments.source;
        // It names folders and Git refs here; this environment makes hex ones.
        let plain = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_');
        if source.handoff_id.is_empty()
            || source.handoff_id.len() > 100
            || !source.handoff_id.chars().all(plain)
        {
            return Err(invalid("The handoff id is not one of a move."));
        }
        if arguments
            .messages
            .iter()
            .any(|said| Timestamp::parse(&said.created_at).is_err())
        {
            return Err(invalid("Every message needs a createdAt that is a date."));
        }
        let project_id = match &arguments.scratch {
            None => {
                let id = arguments.project_id.as_deref();
                let id = id.and_then(|id| ProjectId::new(id).ok());
                id.ok_or_else(|| invalid("A move needs a project or a No project folder."))?
            }
            Some(_) => {
                if arguments.project_id.is_some()
                    || arguments.bundle.is_some()
                    || arguments.worktree_path.is_some()
                    || arguments.branch.is_some()
                    || arguments.subagent_branches.is_some()
                {
                    return Err(invalid(
                        "A No project move picks its own folder and cannot include a Git checkout.",
                    ));
                }
                let folders = self.services.scratch.get();
                let folders =
                    folders.ok_or_else(|| invalid("Could not create a No project folder."))?;
                let id = folders.ensure_scratch().await;
                id.map_err(|error| invalid(error.to_string()))?
            }
        };
        let projects = self.services.projects.get();
        let root = projects.workspace_root(&project_id).await;
        let root = root.map_err(|error| failed(error.to_string()))?;
        let root = root.ok_or_else(|| invalid("The project was not found."))?;
        let carried = arguments.subagent_branches.as_deref().unwrap_or_default();
        if !carried.is_empty() && arguments.bundle.is_none() {
            return Err(invalid("Subagent branches require a Git bundle."));
        }
        if arguments.worktree_path.is_some() && arguments.bundle.is_some() {
            return Err(invalid(
                "A bundle lands in a new worktree; omit worktreePath.",
            ));
        }
        let id = imported_thread_id(
            &source.environment_id,
            &source.thread_id,
            &source.handoff_id,
        );
        let thread_id = ThreadId::new(id).map_err(|_| unwritten())?;
        let held = self.imports.lock(thread_id.clone()).await;
        if self.stopping.is_cancelled() {
            return Err(stopping());
        }
        let mut landed = self.landed(&thread_id).await?;
        let created = landed.is_none();
        let mut workspace = None;
        if created {
            // Only workspace preparation runs after the lookup found no
            // imported thread, so its failures say there is none.
            let none_here = |failure: AgentToolFailure| match self.stopping.is_cancelled() {
                true => stopping(),
                false => AgentToolFailure {
                    code: "thread_not_found",
                    message: failure.message,
                },
            };
            workspace = if let Some(bundle) = &arguments.bundle {
                let made = self
                    .checkout_workspace(&root, &arguments, bundle, &import)
                    .await;
                Some(made.map_err(none_here)?)
            } else if let Some(archive) = &arguments.scratch {
                let made = self
                    .scratch_workspace(
                        &project_id,
                        &thread_id,
                        &arguments.title,
                        archive,
                        &import.upload_owner,
                    )
                    .await;
                Some(made.map_err(none_here)?)
            } else {
                None
            };
            if self.stopping.is_cancelled() {
                if let Some(workspace) = workspace {
                    self.undo(workspace).await;
                }
                return Err(stopping());
            }
            let written = async {
                let events = self.created(
                    &thread_id,
                    &project_id,
                    &arguments,
                    &import,
                    workspace.as_ref(),
                )?;
                let write = Write {
                    events,
                    ..Write::default()
                };
                let sink = self.services.sink.get();
                sink.write(write).await.map_err(|_| unwritten())?;
                Ok::<_, AgentToolFailure>(())
            };
            if let Err(failure) = written.await {
                // A concurrent retry may have written the same events first.
                match self.landed(&thread_id).await {
                    Ok(Some(raced)) => landed = Some(raced),
                    _ => {
                        if let Some(workspace) = workspace {
                            self.undo(workspace).await;
                        }
                        return Err(failure);
                    }
                }
            }
        }
        // A retry, or the loser of a race, continues the thread only as the
        // import that made it.
        if let Some(thread) = &landed {
            if thread.project_id != project_id {
                return Err(failed(format!(
                    "This handoff was already imported into another project ({}).",
                    thread.project_id
                )));
            }
            if session_of(&json!(thread.link_origin)) != session_of(&import.link_origin) {
                return Err(failed(
                    "This handoff was already imported over another link.",
                ));
            }
        }
        if let Some(workspace) = &workspace {
            self.spend(&workspace.upload).await;
        }
        drop(held);
        let run_id = self
            .start_continuation(&thread_id, &arguments, &import)
            .await;
        Ok(json!({
            "threadId": thread_id,
            "projectId": project_id,
            "created": created,
            "runId": run_id,
        }))
    }
}

/// `linkOriginIsFenced`: the call came over a link paired below full access.
fn fenced(origin: &Value) -> bool {
    origin.is_object() && origin["access"] != "full-access" && origin["adopted"] != true
}

fn session_of(origin: &Value) -> Option<&str> {
    origin["sessionId"].as_str()
}

async fn remove_folder(folder: PathBuf) {
    if let Err(error) = tokio::fs::remove_dir_all(&folder).await {
        tracing::warn!(folder = %folder.display(), %error, "a folder of a failed move stayed");
    }
}

#[async_trait]
impl ThreadMoves for Moves {
    async fn propose(
        &self,
        thread_id: &ThreadId,
        instance_id: &ProviderInstanceId,
        arguments: &Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        let proposed = Moves::propose(self, thread_id, instance_id, arguments).await;
        proposed.map_err(|refusal| refusal.agent())
    }

    async fn import(&self, import: ThreadImport) -> Result<Value, AgentToolFailure> {
        // A dropped call must not leave a checkout without its thread, and a
        // stop of the server waits for it to be written or taken back.
        let moves = self.clone();
        let done = self
            .arriving
            .spawn(async move { moves.take_in(import).await });
        done.await.map_err(|_| unwritten())?
    }

    async fn prepare_upload(&self, owner: &str, upload: &Value) -> Result<Value, AgentToolFailure> {
        self.prepare(owner, upload).await
    }

    async fn discard_upload(
        &self,
        owner: &str,
        attachment_id: &str,
    ) -> Result<(), AgentToolFailure> {
        self.discard(owner, attachment_id).await
    }
}
