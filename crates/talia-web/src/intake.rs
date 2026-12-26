//! What happens to a client's command before it is dispatched
//! (`ThreadMessageIntake.dispatchCommand`): uploads are claimed around it, and
//! a provider the project has turned off is refused
//! (`ThreadManagementService.dispatch`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{ClientSession, Feature, Need, Registry, ServerOptions, Want};
use talia_contracts::OrchestrationV2CommandQueuedRunEdit as QueuedRunEdit;
use talia_contracts::OrchestrationV2CommandRuntimeRequestRespond as RuntimeRequestRespond;
use talia_contracts::OrchestrationV2RuntimeRequestResponseCapability as Capability;
use talia_contracts::{GuestMessageId, ThreadGuestMessageStatus};
use talia_documents::DocumentText;
use talia_kernel::{
    Cause, CommandIntake, DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, EventSink,
    OrchestrationRegistry as _, Reads, RunPreparations, Sessions, SettingsReader, StopListener,
    WorkspaceHolds, cause,
};
use talia_model::{
    ClientCommand, Command, CommandId, EventBody, ProviderInstanceId, RecordField, RunId,
    RunStatus, ThreadId, ThreadRecords, TurnItem,
};

use tokio_util::sync::CancellationToken;

use crate::claims;
use crate::cleanup::AttachmentCleanup;
use crate::user_action::UserAction;

/// Provides the [`CommandIntake`].
pub struct IntakeFeature;

impl Feature for IntakeFeature {
    fn name(&self) -> &'static str {
        "intake"
    }

    fn register(&self, app: &mut Registry) {
        let intake = Intake {
            engine: app.needs::<dyn Dispatcher>(),
            sink: app.needs::<dyn EventSink>(),
            reads: app.needs::<dyn Reads>(),
            options: app.needs::<ServerOptions>(),
            env: app.needs::<Env>(),
            settings: app.wants::<dyn SettingsReader>(),
            preparations: app.wants::<dyn RunPreparations>(),
            holds: app.wants::<dyn WorkspaceHolds>(),
            user_action: UserAction {
                reads: app.needs::<dyn Reads>(),
                sessions: app.wants::<dyn Sessions>(),
                env: app.needs::<Env>(),
            },
            retries: Mutex::default(),
            documents: std::sync::OnceLock::new(),
        };
        let intake = Arc::new(intake);
        app.provides::<dyn CommandIntake>(intake.clone());
        app.provides::<dyn StopListener>(intake);
        // What claimed a file also lets it go.
        let cleanup = AttachmentCleanup {
            reads: app.needs::<dyn Reads>(),
            options: app.needs::<ServerOptions>(),
        };
        app.effect("attachment.cleanup", Arc::new(cleanup));
    }
}

struct Intake {
    engine: Need<dyn Dispatcher>,
    sink: Need<dyn EventSink>,
    reads: Need<dyn Reads>,
    options: Need<ServerOptions>,
    env: Need<Env>,
    settings: Want<dyn SettingsReader>,
    preparations: Want<dyn RunPreparations>,
    holds: Want<dyn WorkspaceHolds>,
    user_action: UserAction,
    /// Calls off the retries of a thread that have not started yet.
    retries: Mutex<HashMap<ThreadId, CancellationToken>>,
    documents: std::sync::OnceLock<DocumentText>,
}

#[async_trait]
impl CommandIntake for Intake {
    async fn dispatch(
        &self,
        command: ClientCommand,
        session: &ClientSession,
    ) -> Result<Dispatched, DispatchError> {
        let command = match command {
            ClientCommand::MessageDispatch(mut message) => {
                if let Some(Some(guest)) = &message.guest_message_id {
                    // A guest's message goes out with the files the guest
                    // attached, never ones a client names.
                    let files = self.guest_attachments(&message.thread_id, guest).await?;
                    message.attachments =
                        serde_json::from_value(Value::Array(files)).map_err(unusable)?;
                }
                ClientCommand::MessageDispatch(message)
            }
            // The sign-in layer has refused every command that shows a sign-out
            // by itself; an edit that keeps its files is decided here.
            ClientCommand::QueuedRunEdit(mut edit) if !session.has_scope("providers:manage") => {
                self.keep_queued_attachments(&mut edit).await?;
                ClientCommand::QueuedRunEdit(edit)
            }
            command => command,
        };
        match command {
            ClientCommand::RuntimeRequestRespond(answer)
                if matches!(answer.attachments_by_question_id, Some(Some(_))) =>
            {
                self.answer(*answer).await
            }
            ClientCommand::MessageDispatch(ref message) => {
                let thread = message.thread_id.clone();
                let done = message.done_task_ids.clone().flatten().unwrap_or_default();
                let sent = self.claiming(command).await?;
                // One that is sent again says nothing of a mark set since.
                if !done.is_empty() && !sent.replayed {
                    self.user_action.done(&thread, &done).await;
                }
                Ok(sent)
            }
            ClientCommand::QueuedRunEdit(ref edit) if matches!(edit.attachments, Some(Some(_))) => {
                self.edit(command).await
            }
            command @ ClientCommand::RuntimeRequestRespond(_) => {
                let options = DispatchOptions {
                    can_remember_project_approval: session.has_scope("settings:write"),
                    ..DispatchOptions::default()
                };
                self.send_with(command, options).await
            }
            ClientCommand::PreparedRunRetry(ref retry) => {
                let (thread_id, run_id) = (retry.thread_id.clone(), retry.run_id.clone());
                self.retry_preparation(command, thread_id, run_id).await
            }
            command => self.send(command).await,
        }
    }
}

impl StopListener for Intake {
    fn stopped(&self, thread_id: &ThreadId) {
        if let Some(waiting) = self.retries().remove(thread_id) {
            waiting.cancel();
        }
    }
}

impl Intake {
    /// `ThreadLaunchService.retryPreparation`: the run waits for its folder
    /// again, and the folder is prepared as the first time.
    async fn retry_preparation(
        &self,
        command: ClientCommand,
        thread_id: ThreadId,
        run_id: RunId,
    ) -> Result<Dispatched, DispatchError> {
        let called_off = self.retries().entry(thread_id.clone()).or_default().clone();
        // A stopped preparation may still be removing its checkout.
        if let Some(holds) = self.holds.get()
            && self.was_stopped(&thread_id, &run_id).await?
        {
            tokio::select! {
                () = holds.released(&thread_id) => {}
                () = called_off.cancelled() => {}
            }
        }
        self.check_provider(&command).await?;
        let command_id = Command::from(command.clone()).command_id().clone();
        let engine = Arc::clone(self.engine.get());
        let preparations = self.preparations.get().map(Arc::clone);
        // Only this call starts what the run then waits for, so it goes on when
        // the caller goes away.
        let retry = tokio::spawn(async move {
            // A Stop is told of under this lock ([`StopListener`]).
            let lock = engine.lock_thread(&thread_id).await;
            let why = "Workspace preparation retry was stopped.";
            let options = DispatchOptions {
                called_off: called_off.is_cancelled().then_some(why),
                ..DispatchOptions::default()
            };
            let command = command.into();
            let sent = engine.dispatch_held_with(&lock, command, options).await?;
            drop(lock);
            if let Some(preparations) = preparations {
                preparations
                    .prepare_run(&command_id, &thread_id, &run_id)
                    .await;
            }
            Ok(sent)
        });
        match retry.await {
            Ok(done) => done,
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }

    fn retries(&self) -> MutexGuard<'_, HashMap<ThreadId, CancellationToken>> {
        self.retries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn was_stopped(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<bool, DispatchError> {
        let filter = talia_kernel::RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            ..Default::default()
        };
        let records = self.records(thread_id, &[RecordField::Runs], filter).await;
        let records = records.map_err(|error| DispatchError::Projection {
            thread_id: thread_id.clone(),
            cause: Some(cause(error)),
        })?;
        let mut runs = records.runs.iter();
        Ok(runs.any(|run| run.id == *run_id && run.status == RunStatus::Interrupted))
    }

    fn directory(&self) -> PathBuf {
        self.options.get().state_dir.join("attachments")
    }

    fn documents(&self) -> &DocumentText {
        self.documents
            .get_or_init(|| DocumentText::new(self.env.get().clock.clone()))
    }

    /// The text of the documents whose upload left none.
    async fn extract_text(&self, directory: &std::path::Path, attachments: &[Value]) {
        for attachment in attachments {
            if attachment["type"] == "file"
                && let Some(path) = claims::path_of(directory, attachment)
            {
                self.documents().ensure(&path).await;
            }
        }
    }

    /// Whether this command id was accepted or refused before.
    async fn handled(&self, command_id: &CommandId) -> bool {
        matches!(self.sink.get().receipt(command_id).await, Ok(Some(_)))
    }

    /// `ThreadManagementService.dispatch`
    async fn send(&self, command: ClientCommand) -> Result<Dispatched, DispatchError> {
        self.send_with(command, DispatchOptions::default()).await
    }

    async fn send_with(
        &self,
        command: ClientCommand,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        self.check_provider(&command).await?;
        { self.engine.get() }
            .dispatch(command.into(), options)
            .await
    }

    /// Claims the uploads among a command's `attachments`, then dispatches it
    /// under their new ids.
    async fn claiming(&self, command: ClientCommand) -> Result<Dispatched, DispatchError> {
        let known = Command::from(command.clone());
        let mut wire = serde_json::to_value(&command).map_err(unusable)?;
        let sent = wire["attachments"].as_array().cloned().unwrap_or_default();
        let directory = self.directory();
        let claimed = claims::claim(
            &directory,
            known.thread_id().as_str(),
            &sent,
            self.env.get().uuids.as_ref(),
        )
        .await;
        let claimed = match claimed {
            Ok(claimed) => claimed,
            // The first attempt was handled, so its answer is given again.
            Err(_) if self.handled(known.command_id()).await => return self.send(command).await,
            Err(message) => return Err(refused(message, None)),
        };
        if claimed.paths.is_empty() {
            return self.send(command).await;
        }
        self.extract_text(&directory, &claimed.attachments).await;
        if wire["context"].is_object() {
            claims::remap_context(&mut wire["context"], &sent, &claimed.attachments);
        }
        wire["attachments"] = Value::Array(claimed.attachments);
        let done = match serde_json::from_value(wire) {
            Ok(rewritten) => self.send(rewritten).await,
            Err(error) => Err(unusable(error)),
        };
        match &done {
            Ok(done) => {
                let accepted: Vec<Value> = done
                    .events
                    .iter()
                    .filter_map(|stored| match &stored.event.body {
                        EventBody::MessageUpdated(message) => Some(&message.attachments),
                        _ => None,
                    })
                    .flatten()
                    .map(|attachment| json!(attachment))
                    .collect();
                claims::release_unused(&directory, &claimed.paths, &accepted).await;
            }
            Err(error) if not_accepted(error) => claims::release(&claimed.paths).await,
            // The command may have been committed with these files.
            Err(_) => {}
        }
        done
    }

    /// A queued edit that names its files: the ones that are the thread's
    /// already have to be there still.
    async fn edit(&self, command: ClientCommand) -> Result<Dispatched, DispatchError> {
        let known = Command::from(command.clone());
        if self.handled(known.command_id()).await {
            return self.send(command).await;
        }
        let wire = serde_json::to_value(&command).map_err(unusable)?;
        let directory = self.directory();
        for attachment in wire["attachments"].as_array().into_iter().flatten() {
            if claims::is_pending(attachment) {
                continue;
            }
            let Some(path) = claims::path_of(&directory, attachment) else {
                continue;
            };
            if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
                let name = attachment["name"].as_str().unwrap_or_default();
                let message = format!("Attachment '{name}' cannot be sent: attachment not found.");
                return Err(refused(message, None));
            }
        }
        self.claiming(command).await
    }

    /// An answer's files are claimed question by question. Unless the answer
    /// goes out as a message, their paths are written into it.
    async fn answer(
        &self,
        mut command: RuntimeRequestRespond,
    ) -> Result<Dispatched, DispatchError> {
        let mut paths = Vec::new();
        if let Err(error) = self.prepare_answer(&mut command, &mut paths).await {
            claims::release(&paths).await;
            return Err(error);
        }
        let request_id = command.request_id.clone();
        let command = ClientCommand::RuntimeRequestRespond(Box::new(command));
        let done = self.send(command).await;
        match &done {
            Ok(done) => {
                // A replay answers with the first attempt's items, whose files
                // are the ones to keep. Without an item it is not known.
                let mut answered = false;
                let mut accepted = Vec::new();
                for stored in &done.events {
                    let EventBody::TurnItemUpdated(item) = &stored.event.body else {
                        continue;
                    };
                    let TurnItem::UserInputRequest(card) = item.as_ref() else {
                        continue;
                    };
                    if card.request_id != request_id {
                        continue;
                    }
                    answered = true;
                    if let Some(Some(answer)) = &card.question_answer {
                        let files = answer.attachments_by_question_id.values().flatten();
                        accepted.extend(files.map(|file| json!(file)));
                    }
                }
                if answered {
                    claims::release_unused(&self.directory(), &paths, &accepted).await;
                }
            }
            Err(error) if not_accepted(error) => claims::release(&paths).await,
            Err(_) => {}
        }
        done
    }

    /// Fills `command` with the claimed files; `paths` gets the copies made,
    /// also when it fails.
    async fn prepare_answer(
        &self,
        command: &mut RuntimeRequestRespond,
        paths: &mut Vec<PathBuf>,
    ) -> Result<(), DispatchError> {
        let directory = self.directory();
        let Some(Some(by_question)) = &mut command.attachments_by_question_id else {
            return Ok(());
        };
        let sent: Vec<Value> = by_question
            .values()
            .flatten()
            .map(|file| json!(file))
            .collect();
        claims::check_limits(&sent).map_err(|message| refused(message, None))?;
        let mut claimed_by_question = Vec::new();
        for (question, files) in by_question.iter_mut() {
            let sent: Vec<Value> = files.iter().map(|file| json!(file)).collect();
            let claimed = claims::claim(
                &directory,
                command.thread_id.as_str(),
                &sent,
                self.env.get().uuids.as_ref(),
            )
            .await
            .map_err(|message| refused(message, None))?;
            paths.extend(claimed.paths);
            *files = serde_json::from_value(json!(claimed.attachments)).map_err(unusable)?;
            claimed_by_question.push((question.clone(), claimed.attachments));
        }

        // An answer by message carries its files as message attachments.
        let filter = talia_kernel::RecordFilter {
            runtime_request_statuses: Some(vec!["pending"]),
            ..Default::default()
        };
        let records = self
            .records(&command.thread_id, &[RecordField::RuntimeRequests], filter)
            .await
            .map_err(|error| {
                refused(
                    "Failed to read the question.".to_owned(),
                    Some(cause(error)),
                )
            })?;
        let by_message = records
            .runtime_requests
            .iter()
            .find(|request| request.id == command.request_id)
            .is_some_and(|request| matches!(request.response_capability, Capability::Message(_)));

        let mut answers = command.answers.take().flatten().unwrap_or_default();
        if !by_message {
            for (question, files) in claimed_by_question {
                if files.is_empty() {
                    continue;
                }
                let mut lines = Vec::with_capacity(files.len());
                for file in &files {
                    lines.push(reference(&directory, file, self.documents()).await?);
                }
                let text = lines.join("\n");
                let answer = match answers.get(&question) {
                    Some(Value::Array(given)) => {
                        let mut given = given.clone();
                        given.push(text.into());
                        Value::Array(given)
                    }
                    Some(Value::String(given)) if !given.is_empty() => {
                        format!("{given}\n\n{text}").into()
                    }
                    _ => text.into(),
                };
                answers.insert(question, answer);
            }
        }
        command.answers = Some(Some(answers));
        Ok(())
    }

    /// The files of the guest's message that still waits. One that no longer
    /// waits has none, and the engine refuses or replays the send.
    async fn guest_attachments(
        &self,
        thread_id: &ThreadId,
        guest: &GuestMessageId,
    ) -> Result<Vec<Value>, DispatchError> {
        let failed =
            |why: Cause| refused("Failed to read the guest message.".to_owned(), Some(why));
        let records = self
            .records(thread_id, &[], Default::default())
            .await
            .map_err(|error| failed(cause(error)))?;
        if records.thread.deleted_at.is_some() {
            return Err(failed(cause(DispatchError::Projection {
                thread_id: thread_id.clone(),
                cause: None,
            })));
        }
        let message = records.thread.guest_share.flatten().and_then(|share| {
            share.messages.into_iter().find(|message| {
                message.id == *guest && message.status == ThreadGuestMessageStatus::Pending
            })
        });
        let files = message.and_then(|message| message.attachments.flatten());
        Ok(files
            .into_iter()
            .flatten()
            .map(|file| json!(file))
            .collect())
    }

    /// `withQueuedAttachmentsOnSignOutText`: an edit that says `/logout` and
    /// leaves the files as they are signs the provider out only when the queued
    /// message has none, which needs `providers:manage`.
    async fn keep_queued_attachments(&self, edit: &mut QueuedRunEdit) -> Result<(), DispatchError> {
        if edit.attachments.is_some()
            || !talia_rules::is_provider_sign_out_prompt(&edit.text, &[])
            // A retry replays its receipt, also after the run left the queue.
            || self.handled(&edit.command_id).await
        {
            return Ok(());
        }
        let projection = |error| DispatchError::Projection {
            thread_id: edit.thread_id.clone(),
            cause: Some(cause(error)),
        };
        let filter = talia_kernel::RecordFilter {
            run_ids: Some(vec![edit.run_id.clone()]),
            ..Default::default()
        };
        let records = self
            .records(&edit.thread_id, &[RecordField::Runs], filter)
            .await
            .map_err(projection)?;
        let queued = records
            .runs
            .iter()
            .find(|run| run.id == edit.run_id && run.status == RunStatus::Queued);
        let mut files = Vec::new();
        if let Some(run) = queued {
            let filter = talia_kernel::RecordFilter {
                message_ids: Some(vec![run.user_message_id.clone()]),
                ..Default::default()
            };
            let records = self
                .records(&edit.thread_id, &[RecordField::Messages], filter)
                .await
                .map_err(projection)?;
            files = records
                .messages
                .into_iter()
                .find(|message| message.id == run.user_message_id)
                .map_or_else(Vec::new, |message| message.attachments);
        }
        if files.is_empty() {
            return Err(DispatchError::ProvidersManageRequired);
        }
        edit.attachments = Some(Some(files));
        Ok(())
    }

    async fn records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: talia_kernel::RecordFilter,
    ) -> Result<ThreadRecords, talia_kernel::ReadError> {
        self.reads
            .get()
            .thread_records(thread_id, fields, filter)
            .await
    }

    /// `assertDispatchTargetEnabled`: a command that starts work on a provider
    /// the project has turned off is refused, unless it was handled before.
    async fn check_provider(&self, command: &ClientCommand) -> Result<(), DispatchError> {
        use ClientCommand as C;
        let Some(settings) = self.settings.get() else {
            return Ok(());
        };
        let (thread_id, run_id) = match command {
            C::MessageDispatch(message) => (&message.thread_id, None),
            C::ThreadMetadataUpdate(update) if matches!(update.continuation, Some(Some(_))) => {
                (&update.thread_id, None)
            }
            C::DelegatedTaskRequest(task) => (&task.parent_thread_id, None),
            C::PreparedRunRelease(release) => (&release.thread_id, Some(&release.run_id)),
            C::PreparedRunRetry(retry) => (&retry.thread_id, Some(&retry.run_id)),
            _ => return Ok(()),
        };
        let filter = talia_kernel::RecordFilter {
            run_ids: run_id.map(|run| vec![run.clone()]),
            ..Default::default()
        };
        let fields: &[RecordField] = match run_id {
            Some(_) => &[RecordField::Runs],
            None => &[],
        };
        let records = self
            .records(thread_id, fields, filter)
            .await
            .map_err(|error| DispatchError::Projection {
                thread_id: thread_id.clone(),
                cause: Some(cause(error)),
            })?;
        let selected = &records.thread.model_selection.instance_id;
        let instance: &ProviderInstanceId = match command {
            C::MessageDispatch(message) => match &message.model_selection {
                Some(Some(selection)) => &selection.instance_id,
                _ => selected,
            },
            C::DelegatedTaskRequest(task) => &task.model_selection.instance_id,
            C::PreparedRunRelease(_) | C::PreparedRunRetry(_) => {
                let run = records.runs.iter().find(|run| Some(&run.id) == run_id);
                let Some(run) = run else { return Ok(()) };
                &run.provider_instance_id
            }
            _ => selected,
        };
        let project_id = &records.thread.project_id;
        if talia_rules::resolve_project_provider_instance_enabled(
            &settings.current(),
            Some(project_id.as_str()),
            instance.as_str(),
        ) || self
            .handled(Command::from(command.clone()).command_id())
            .await
        {
            return Ok(());
        }
        Err(DispatchError::ProviderDisabled {
            instance_id: instance.clone(),
            project_id: project_id.clone(),
        })
    }
}

/// The line that names a file in an answer (`appendUserInputAttachmentPaths`).
async fn reference(
    directory: &std::path::Path,
    file: &Value,
    documents: &DocumentText,
) -> Result<String, DispatchError> {
    let name = file["name"].as_str().unwrap_or_default();
    let gone = || {
        let message = format!("Attachment '{name}' is no longer available. Attach it again.");
        refused(message, None)
    };
    let path = claims::path_of(directory, file).ok_or_else(gone)?;
    match tokio::fs::try_exists(&path).await {
        Ok(true) => {}
        Ok(false) => return Err(gone()),
        Err(error) => {
            let message = format!("Could not access attachment '{name}'.");
            return Err(refused(message, Some(cause(error))));
        }
    }
    let quoted = |text: &str| talia_json::to_string(text).map_err(unusable);
    let text = match documents.ensure(&path).await {
        Some(text) => format!(" (text extracted to: {})", quoted(&text.to_string_lossy())?),
        None => String::new(),
    };
    Ok(format!(
        "Attached {} {}: {}{text}",
        file["type"].as_str().unwrap_or_default(),
        quoted(name)?,
        quoted(&path.to_string_lossy())?,
    ))
}

/// `AttachmentClaimError`
fn refused(message: String, why: Option<Cause>) -> DispatchError {
    DispatchError::Attachment {
        message,
        cause: why,
    }
}

/// A command that no longer reads as one once its files are filled in.
fn unusable(error: impl std::error::Error + Send + Sync + 'static) -> DispatchError {
    refused(
        "The attachments of this command could not be read.".to_owned(),
        Some(cause(error)),
    )
}

/// Whether the command certainly stored nothing (`dispatchWasNotAccepted`).
fn not_accepted(error: &DispatchError) -> bool {
    !matches!(
        error,
        DispatchError::Dispatch { .. } | DispatchError::EventStream { .. }
    )
}
