//! `ThreadLaunchService.launch` (`ThreadLaunchService.ts:1567-1918`).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde_json::{Map, Value, json};
use talia_app::{Need, ServerOptions, Want};
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2ThreadLaunchInput as LaunchInput,
    OrchestrationV2ThreadLaunchWorkspaceStrategy as WorkspaceStrategy,
};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    AttachmentTexts, CheckpointScopes, DispatchError, DispatchOptions, Dispatched, Dispatcher, Env,
    EventSink, PolicyResolver, ProjectClones, ProjectFolders, ReadError, Reads, ReceiptStatus,
    RecordFilter, ScratchFolders, SettingsReader, WorktreeLaunches, cause,
};
use talia_model::*;
use talia_prims::ids;
use talia_rules::resolve_project_provider_instance_enabled;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::error::{LaunchError, Underlying};
use crate::names::BranchNames;
use crate::prepare::Preparation;
use crate::projection;
use crate::strategy::{self, Checked, ServerFields};

/// What a launch calls.
#[derive(Clone)]
pub struct Services {
    pub dispatcher: Need<dyn Dispatcher>,
    pub sink: Need<dyn EventSink>,
    pub reads: Need<dyn Reads>,
    pub env: Need<Env>,
    pub options: Need<ServerOptions>,
    pub projects: Want<dyn ProjectFolders>,
    pub settings: Want<dyn SettingsReader>,
    pub policy: Want<dyn PolicyResolver>,
    pub scopes: Want<dyn CheckpointScopes>,
    pub worktrees: Want<dyn WorktreeLaunches>,
    pub names: Want<dyn BranchNames>,
}

#[derive(Clone)]
pub struct Launcher(Arc<Inner>);

struct Inner {
    services: Services,
    /// The folders of threads without a project.
    scratch: OnceLock<Want<dyn ScratchFolders>>,
    /// The projects whose repository is being cloned.
    clones: OnceLock<Want<dyn ProjectClones>>,
    /// Who makes the text of attached documents.
    texts: OnceLock<Want<dyn AttachmentTexts>>,
    git: OnceLock<GitDriver>,
    /// Launches whose folder is being prepared.
    scheduled: Mutex<HashSet<CommandId>>,
    tasks: TaskTracker,
    stop: CancellationToken,
}

impl Launcher {
    pub fn new(services: Services) -> Self {
        Self(Arc::new(Inner {
            services,
            scratch: OnceLock::new(),
            clones: OnceLock::new(),
            texts: OnceLock::new(),
            git: OnceLock::new(),
            scheduled: Mutex::default(),
            tasks: TaskTracker::new(),
            stop: CancellationToken::new(),
        }))
    }

    /// Gives each thread of the No project project a folder of its own.
    #[must_use]
    pub fn with_scratch(self, scratch: Want<dyn ScratchFolders>) -> Self {
        // Only the first one given counts.
        let _ = self.0.scratch.set(scratch);
        self
    }

    /// Refuses a thread in a project that has no repository yet.
    #[must_use]
    pub fn with_clones(self, clones: Want<dyn ProjectClones>) -> Self {
        // Only the first one given counts.
        let _ = self.0.clones.set(clones);
        self
    }

    /// With who makes the text of a first message's documents.
    #[must_use]
    pub fn with_texts(self, texts: Want<dyn AttachmentTexts>) -> Self {
        // Only the first is kept.
        let _ = self.0.texts.set(texts);
        self
    }

    /// `rejectCommandsDuringClone`, the first thing a launch is asked.
    fn refuse_during_clone(&self, input: &LaunchInput) -> Result<(), LaunchError> {
        let clones = self.0.clones.get().and_then(Want::get);
        match clones.and_then(|clones| clones.refusal(&input.project_id)) {
            Some(why) => Err(LaunchError::Operation {
                command_id: input.command_id.clone(),
                operation: "resolve-project",
                cause: Underlying::Cloning(why),
            }),
            None => Ok(()),
        }
    }

    pub(crate) fn texts(&self) -> Option<&Arc<dyn AttachmentTexts>> {
        self.0.texts.get().and_then(Want::get)
    }

    pub(crate) fn scratch(&self) -> Option<&Arc<dyn ScratchFolders>> {
        self.0.scratch.get().and_then(Want::get)
    }

    /// Refuses what cannot work, then creates or takes over the thread, sends
    /// its first message and prepares its folder in the background. Answers with the encoded
    /// `OrchestrationV2ThreadLaunchResult`.
    ///
    /// It runs to its end when the caller goes away: the first message commits a
    /// run that only this call schedules.
    pub async fn launch(&self, input: LaunchInput) -> Result<Value, LaunchError> {
        self.launch_as(input, None).await
    }

    pub(crate) async fn launch_as(
        &self,
        input: LaunchInput,
        server: Option<ServerFields>,
    ) -> Result<Value, LaunchError> {
        let this = self.clone();
        match self
            .0
            .tasks
            .spawn(async move {
                this.refuse_during_clone(&input)?;
                let scheduled = server
                    .as_ref()
                    .is_some_and(|server| server.scheduled_task_id.is_some());
                let mut checked = this.checked_strategy(&input, scheduled).await?;
                checked.server = server;
                this.intake(input, checked).await
            })
            .await
        {
            Ok(result) => result,
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(_) => Err(LaunchError::Stopped),
        }
    }

    /// Waits until every launch and preparation has ended.
    pub async fn settled(&self) {
        self.0.tasks.close();
        self.0.tasks.wait().await;
        self.0.tasks.reopen();
    }

    /// Stops retrying what cannot be written and waits for the rest.
    pub async fn shutdown(&self) {
        self.0.stop.cancel();
        self.settled().await;
    }

    pub(crate) fn services(&self) -> &Services {
        &self.0.services
    }

    pub(crate) fn tasks(&self) -> &TaskTracker {
        &self.0.tasks
    }

    pub(crate) fn stopping(&self) -> &CancellationToken {
        &self.0.stop
    }

    fn scheduled(&self) -> std::sync::MutexGuard<'_, HashSet<CommandId>> {
        self.0
            .scheduled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// False when the preparation is under way.
    pub(crate) fn reserve_preparation(&self, command_id: &CommandId) -> bool {
        self.scheduled().insert(command_id.clone())
    }

    pub(crate) fn release_preparation(&self, command_id: &CommandId) {
        self.scheduled().remove(command_id);
    }

    /// The folder of a project, or `None` when there is no such project.
    pub(crate) async fn project_folder(
        &self,
        project_id: &ProjectId,
    ) -> Result<Option<String>, Underlying> {
        let Some(projects) = self.0.services.projects.get() else {
            return Err(Underlying::Text(
                "Projects are not available on this server yet.",
            ));
        };
        projects
            .workspace_root(project_id)
            .await
            .map_err(Underlying::Port)
    }

    pub(crate) fn git(&self) -> &GitDriver {
        self.0.git.get_or_init(|| {
            let services = &self.0.services;
            let mut settings = GitSettings::new(std::env::vars_os().collect());
            settings.ceiling = Some(services.options.get().base_dir.clone());
            GitDriver::new(settings, Arc::clone(&services.env.get().uuids))
        })
    }

    /// The branch checked out in `folder`.
    pub(crate) async fn current_branch(&self, folder: &str) -> Option<String> {
        self.git()
            .current_branch(folder.as_ref())
            .await
            .unwrap_or(None)
    }

    pub(crate) async fn dispatch(&self, command: Value) -> Result<Dispatched, Underlying> {
        let command: ClientCommand =
            serde_json::from_value(command).map_err(|error| Underlying::Port(cause(error)))?;
        self.0
            .services
            .dispatcher
            .get()
            .dispatch(command.into(), DispatchOptions::default())
            .await
            .map_err(Underlying::from)
    }

    /// The runs and the thread itself, as `getThreadRecords` reads them.
    pub(crate) async fn records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
    ) -> Result<ThreadRecords, Underlying> {
        self.0
            .services
            .reads
            .get()
            .thread_records(thread_id, fields, RecordFilter::default())
            .await
            .map_err(|error| projection_error(thread_id, error))
    }

    pub(crate) async fn run(
        &self,
        input: LaunchInput,
        Checked {
            strategy,
            project_check_started_at,
            server,
        }: Checked,
    ) -> Result<Value, LaunchError> {
        let command_id = input.command_id.clone();
        let project_id = input.project_id.clone();
        let failed = |operation: &'static str| {
            let command_id = command_id.clone();
            move |cause: Underlying| LaunchError::Operation {
                command_id,
                operation,
                cause,
            }
        };
        let services = &self.0.services;
        let reuse = input.reuse_existing_thread.flatten() == Some(true);
        let given = input.thread_id.clone().flatten();

        let folder = self
            .project_folder(&project_id)
            .await
            .map_err(failed("resolve-project"))?
            .ok_or_else(|| failed("resolve-project")(Underlying::Text("Project not found.")))?;
        if reuse && given.is_none() {
            return Err(failed("update-thread")(Underlying::Text(
                "Reusing an existing thread requires a thread id.",
            )));
        }
        let receipt = self
            .receipt(&command_id)
            .await
            .map_err(failed("read-receipt"))?;
        let instance_id = &input.model_selection.instance_id;
        if receipt.is_none()
            && services.settings.get().is_some_and(|settings| {
                !resolve_project_provider_instance_enabled(
                    &settings.current(),
                    Some(project_id.as_str()),
                    instance_id.as_str(),
                )
            })
        {
            return Err(LaunchError::ProviderDisabled {
                instance_id: instance_id.clone(),
                project_id,
            });
        }
        // A retry brings no thread id, and a new one would clash with its receipt.
        let reusable = receipt.as_ref().filter(|receipt| {
            given.is_none()
                && receipt.status == ReceiptStatus::Accepted
                && receipt.command_type == "thread.create"
        });
        let candidate = match (given.clone(), reusable) {
            (Some(thread_id), _) => thread_id,
            (None, Some(receipt)) => receipt.thread_id.clone(),
            (None, None) => {
                let uuid = services.env.get().uuids.v4();
                ThreadId::new(ids::thread(None, Some(project_id.as_str()), &uuid))
                    .map_err(|error| failed("create-thread")(Underlying::Port(cause(error))))?
            }
        };
        if reusable.is_some() {
            let thread = self
                .thread(&candidate)
                .await
                .map_err(failed("create-thread"))?
                .ok_or_else(|| failed("create-thread")(Underlying::Text("Thread not found.")))?;
            if thread.project_id != project_id {
                return Err(failed("resolve-project")(Underlying::Text(
                    "Project identity changed.",
                )));
            }
        }
        if reuse && receipt.is_none() {
            self.check_reusable(&candidate, &project_id)
                .await
                .map_err(failed("update-thread"))?;
        }

        // A thread without a project works in a folder of its own. A retry keeps
        // the one it has.
        let strategy = match (strategy, self.scratch()) {
            (WorkspaceStrategy::Root(root), Some(scratch)) if receipt.is_none() => {
                let text = input
                    .initial_message
                    .as_ref()
                    .and_then(Option::as_ref)
                    .map_or_else(|| input.title.as_str(), |message| message.text.as_str());
                let folder = scratch
                    .folder_for_thread(&project_id, &candidate, text)
                    .await
                    .map_err(|error| failed("provision-worktree")(Underlying::Port(error)))?;
                match folder {
                    Some(folder) => serde_json::from_value(json!({
                        "type": "existing_worktree",
                        "worktreePath": folder,
                    }))
                    .map_err(|error| {
                        failed("provision-worktree")(Underlying::Port(cause(error)))
                    })?,
                    None => WorkspaceStrategy::Root(root),
                }
            }
            (strategy, _) => strategy,
        };

        // A launch into the project folder that names no branch records the
        // folder's, as the composer does.
        let branch = match (&strategy, strategy::branch(&strategy)) {
            (WorkspaceStrategy::Root(_), None) => self.current_branch(&folder).await,
            (_, branch) => branch.map(str::to_owned),
        };
        let worktree_path = match &strategy {
            WorkspaceStrategy::ExistingWorktree(existing) => Some(existing.worktree_path.as_str()),
            _ => None,
        };
        let strategy_json = json!(strategy);
        let creation_source = input
            .creation_source
            .flatten()
            .map_or_else(|| json!("web"), |source| json!(source));
        let created_by = server
            .as_ref()
            .map_or_else(|| json!("user"), |server| json!(server.created_by));
        let message = input.initial_message.clone().flatten().map(|message| {
            let message_id = message.message_id.flatten().map_or_else(
                || {
                    let uuid = services.env.get().uuids.v4();
                    ids::message(candidate.as_str(), 1, &uuid)
                },
                String::from,
            );
            let mut fields = Map::new();
            fields.insert("messageId".into(), message_id.into());
            fields.insert("text".into(), message.text.into());
            fields.insert("attachments".into(), json!(message.attachments));
            if let Some(context) = message.context.flatten() {
                fields.insert("context".into(), json!(context));
            }
            if input.generate_title.flatten() == Some(true) {
                fields.insert("titleSeed".into(), json!(input.title));
            }
            if let Some(server) = &server {
                if let Some(task_id) = &server.scheduled_task_id {
                    fields.insert("scheduledTaskId".into(), task_id.as_str().into());
                }
                if let Some(sender) = &server.sender_thread_id {
                    fields.insert("senderThreadId".into(), json!(sender));
                }
                if let Some(sender) = &server.link.sender {
                    fields.insert("linkedSender".into(), sender.clone());
                }
                if let Some(schema) = &server.output_schema {
                    fields.insert("outputSchema".into(), schema.clone());
                }
            }
            fields
        });

        let claim = if reuse {
            json!({
                "type": "thread.metadata.update",
                "commandId": command_id,
                "threadId": candidate,
                "expectedEmpty": true,
            })
        } else {
            let mut command = json!({
                "type": "thread.create",
                "commandId": command_id,
                "threadId": candidate,
                "projectId": project_id,
                "title": input.title,
                "modelSelection": input.model_selection,
                "runtimeMode": input.runtime_mode,
                "interactionMode": input.interaction_mode,
                "branch": branch,
                "worktreePath": worktree_path,
                "createdBy": created_by,
                "creationSource": creation_source,
            });
            if let Some(link) = server.as_ref().map(|server| &server.link) {
                // The command keeps `delegatedFrom` only beside `linkOrigin`.
                for (field, value) in [
                    ("linkOrigin", &link.origin),
                    ("delegatedFrom", &link.delegated_from),
                    ("workflowRun", &link.workflow_run),
                ] {
                    if let Some(value) = value {
                        command[field] = value.clone();
                    }
                }
            }
            // A task's title is one its owner chose.
            if server.as_ref().is_some_and(|server| server.title_renamed) {
                command["titleRenamed"] = json!(true);
            }
            if let Some(origin) = server.as_ref().and_then(|it| it.workflow_run.as_ref()) {
                command["workflowRun"] = origin.clone();
            }
            if let Some(overrides) = server.as_ref().and_then(|it| it.tool_overrides.as_ref()) {
                command["toolOverrides"] = overrides.clone();
            }
            if let Some(review) = server
                .as_ref()
                .and_then(|it| it.review_pull_request.as_ref())
            {
                command["reviewPullRequest"] = review.clone();
            }
            if let Some(group) = input.group.clone().flatten() {
                command["group"] = json!(group);
            }
            if let Some(message) = &message {
                let mut initial = message.clone();
                initial.insert("workspaceStrategy".into(), strategy_json.clone());
                command["initialMessage"] = initial.into();
            }
            command
        };
        let claim_step = if reuse {
            "update-thread"
        } else {
            "create-thread"
        };
        let claimed = self.dispatch(claim).await.map_err(failed(claim_step))?;
        let thread_id = claimed
            .events
            .iter()
            .find(|stored| stored.event.body.kind().starts_with("thread."))
            .map_or_else(
                || candidate.clone(),
                |stored| stored.event.thread_id.clone(),
            );
        // Of an old claim the log keeps the thread's creation and the receipt, but
        // not the run's: the thread itself says whether its message was sent.
        let sent = match &input.initial_message {
            Some(Some(message)) if claimed.replayed && run_created(&claimed).is_none() => {
                match message.message_id.clone().flatten() {
                    // Which of a reused thread's runs it was, nothing says.
                    None if reuse => None,
                    id => self
                        .run_of_message(&thread_id, id.as_ref())
                        .await
                        .map_err(failed("resolve-project"))?,
                }
            }
            _ => None,
        };
        let includes_message = run_created(&claimed).is_some();
        // Only a fresh claim carrying the message owns this attempt's copies.
        let verify_step = if includes_message && !claimed.replayed {
            "verify-thread"
        } else {
            "resolve-project"
        };
        let committed = self.thread(&thread_id).await.map_err(failed(verify_step))?;
        let Some(committed) = committed.filter(|thread| thread.project_id == project_id) else {
            return Err(failed(verify_step)(Underlying::Text(
                "Project identity changed.",
            )));
        };

        let mut run_id = None;
        let mut sequence = None;
        let mut already_accepted = false;
        if let Some(message) = message {
            // A new thread's claim carries its first message. A reused thread, or
            // a replayed claim that carried none, takes it in a command of its own.
            let accepted = if includes_message {
                claimed.clone()
            } else {
                let message_command = CommandId::new(format!("{command_id}:initial-message"))
                    .map_err(|error| failed("dispatch-message")(Underlying::Port(cause(error))))?;
                already_accepted = self
                    .receipt(&message_command)
                    .await
                    .map_err(failed("read-receipt"))?
                    .is_some();
                if !already_accepted && sent.is_some() {
                    // It came with the claim.
                    claimed.clone()
                } else {
                    let mut command = Value::Object(message);
                    command["type"] = json!("message.dispatch");
                    command["commandId"] = json!(message_command);
                    command["threadId"] = json!(thread_id);
                    command["modelSelection"] = json!(input.model_selection);
                    command["dispatchMode"] =
                        json!({ "type": "defer_start", "workspaceStrategy": strategy_json });
                    command["createdBy"] = created_by.clone();
                    command["creationSource"] = creation_source;
                    self.dispatch(command)
                        .await
                        .map_err(failed("dispatch-message"))?
                }
            };
            already_accepted |= accepted.replayed;
            sequence = Some(accepted.sequence);
            run_id = run_created(&accepted).or(sent);
            if run_id.is_none() {
                return Err(failed("dispatch-message")(Underlying::Text(
                    "Initial message was accepted without a durable run.",
                )));
            }
        }

        // A launch without a message has no run to resume: its retry prepares the
        // worktree again while the thread has none, as a cancelled setup leaves it.
        let resumes_empty = run_id.is_none()
            && receipt.is_some()
            && matches!(strategy, WorkspaceStrategy::Worktree(_))
            && committed.worktree_path.is_none();
        if (run_id.is_some() || receipt.is_none() || resumes_empty)
            && self.reserve_preparation(&command_id)
        {
            let of_a_task = server
                .as_ref()
                .is_some_and(|server| server.scheduled_task_id.is_some());
            let preparation = Preparation {
                scheduled: of_a_task,
                command_id: command_id.clone(),
                reservation: command_id.clone(),
                project_id: project_id.clone(),
                thread_id: thread_id.clone(),
                run_id,
                strategy,
                asked_by: server
                    .filter(|server| server.created_by == Actor::Agent)
                    .map(|server| server.sender_thread_id.unwrap_or_else(|| thread_id.clone())),
                message: None,
                again: None,
                project_check_started_at,
            };
            let scheduled = self
                .resume(preparation, receipt.is_some(), resumes_empty)
                .await;
            if let Err(error) = scheduled {
                self.release_preparation(&command_id);
                return Err(failed("update-thread")(error));
            }
        }
        let projection = projection::read(services.reads.get().as_ref(), &thread_id)
            .await
            .map_err(|error| failed("create-thread")(projection_error(&thread_id, error)))?;

        let mut result = json!({
            "threadId": thread_id,
            "projection": projection,
            // An attempt that failed after claiming the thread recorded nothing,
            // so only a repeat of the final write counts as resumed.
            "resumed": if input.initial_message.flatten().is_none() {
                receipt.is_some() || claimed.replayed
            } else {
                already_accepted
            },
        });
        if let Some(sequence) = sequence {
            result["sequence"] = json!(sequence);
        }
        Ok(result)
    }

    /// Schedules the preparation, unless an earlier attempt already did what
    /// there is to do. The caller holds the launch's reservation, which this
    /// takes over when it succeeds.
    pub(crate) async fn resume(
        &self,
        mut preparation: Preparation,
        is_retry: bool,
        resumes_empty: bool,
    ) -> Result<(), Underlying> {
        let thread_id = preparation.thread_id.clone();
        if resumes_empty {
            // An overlapping retry may have bound a worktree since the thread was read.
            let latest = self.thread(&thread_id).await?;
            if latest.is_none_or(|thread| thread.worktree_path.is_some()) {
                self.release_preparation(&preparation.reservation);
                return Ok(());
            }
            // The first attempt's commands have their receipts.
            let uuid = self.0.services.env.get().uuids.v4();
            let command_id = format!("{}:resume:{uuid}", preparation.command_id);
            preparation.command_id =
                CommandId::new(command_id).map_err(|error| Underlying::Port(cause(error)))?;
        }
        let Some(run_id) = &preparation.run_id else {
            self.schedule(preparation, 0);
            return Ok(());
        };
        let sequence = { self.0.services.sink.get() }
            .latest_sequence(Some(&thread_id))
            .await
            .map_err(|error| Underlying::Port(cause(error)))?;
        let current = self.records(&thread_id, &[RecordField::Runs]).await?;
        let run = current.runs.iter().find(|run| run.id == *run_id);
        let Some(run) = run.filter(|run| run.status == RunStatus::Preparing) else {
            self.release_preparation(&preparation.reservation);
            return Ok(());
        };
        if is_retry {
            let accepted = run.workspace_preparation.clone().flatten();
            preparation.strategy =
                strategy::of_retry(preparation.strategy, accepted, &current.thread);
        }
        let message = self.user_message(&current.thread, run).await?;
        preparation.asked_by = asking_agent(&current.thread, message.as_ref());
        // A retry comes without what the launch knew; the message still says
        // that nobody is there to choose repositories.
        preparation.scheduled |= message
            .as_ref()
            .is_some_and(|it| matches!(it.scheduled_task_id, Some(Some(_))));
        preparation.message = message;
        self.schedule(preparation, sequence);
        Ok(())
    }

    /// The run that `message` began; without an id the thread's first.
    async fn run_of_message(
        &self,
        thread_id: &ThreadId,
        message: Option<&MessageId>,
    ) -> Result<Option<RunId>, Underlying> {
        let runs = self.records(thread_id, &[RecordField::Runs]).await?.runs;
        let of_message = |run: &&Run| message.is_none_or(|id| run.user_message_id == *id);
        let first = runs.iter().filter(of_message).min_by_key(|run| run.ordinal);
        Ok(first.map(|run| run.id.clone()))
    }

    async fn user_message(
        &self,
        thread: &Thread,
        run: &Run,
    ) -> Result<Option<Message>, Underlying> {
        let filter = RecordFilter {
            message_ids: Some(vec![run.user_message_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.0.services.reads.get();
        let records = reads
            .thread_records(&thread.id, &[RecordField::Messages], filter)
            .await
            .map_err(|error| projection_error(&thread.id, error))?;
        Ok({ records.messages.into_iter() }.find(|it| it.id == run.user_message_id))
    }

    pub(crate) async fn receipt(
        &self,
        command_id: &CommandId,
    ) -> Result<Option<talia_kernel::CommandReceipt>, Underlying> {
        self.0
            .services
            .sink
            .get()
            .receipt(command_id)
            .await
            .map_err(|error| Underlying::Port(cause(error)))
    }

    /// `getThreadShell`: a deleted thread has none.
    async fn thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, Underlying> {
        let thread = self
            .0
            .services
            .reads
            .get()
            .find_thread(thread_id)
            .await
            .map_err(|error| projection_error(thread_id, error))?;
        Ok(thread.filter(|thread| thread.deleted_at.is_none()))
    }

    async fn check_reusable(
        &self,
        thread_id: &ThreadId,
        project_id: &ProjectId,
    ) -> Result<(), Underlying> {
        let records = self.records(thread_id, &[RecordField::Runs]).await?;
        let thread = &records.thread;
        if thread.project_id != *project_id
            || thread.archived_at.is_some()
            || thread.deleted_at.is_some()
            || self
                .0
                .services
                .reads
                .get()
                .message_count(thread_id)
                .await
                .map_err(|error| projection_error(thread_id, error))?
                > 0
            || !records.runs.is_empty()
        {
            return Err(Underlying::Text(
                "Only an empty active thread in the target project can change workspace during launch.",
            ));
        }
        Ok(())
    }
}

fn projection_error(thread_id: &ThreadId, error: ReadError) -> Underlying {
    DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    }
    .into()
}

fn run_created(dispatched: &Dispatched) -> Option<RunId> {
    dispatched
        .events
        .iter()
        .find_map(|stored| match &stored.event.body {
            EventBody::RunCreated(run) => Some(run.id.clone()),
            _ => None,
        })
}

/// The thread whose agent sent the message of a run, or `None` for a user's
/// (`askedByAgent`). It limits what of the project may run for it.
fn asking_agent(thread: &Thread, message: Option<&Message>) -> Option<ThreadId> {
    let created_by = message.map_or(thread.created_by, |it| it.created_by);
    if created_by != Actor::Agent {
        return None;
    }
    let sender = message.and_then(|message| message.sender_thread_id.clone().flatten());
    Some(sender.unwrap_or_else(|| thread.id.clone()))
}
