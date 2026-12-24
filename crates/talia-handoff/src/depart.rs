//! The move itself, from `departing`: package, send, import, then mark the
//! thread departed (`ThreadHandoff.ts`, `departOnce`). A thread is marked moved
//! only after the other side said it has it. While that is not known, it stays
//! `departing` and takes no turns here.

use serde_json::{Map, Value, json};
use talia_contracts::{
    AuthMcpClientAccess as Access, OrchestrationV2ThreadHandoff as Handoff,
    OrchestrationV2ThreadHandoffVariant1 as Departing,
    OrchestrationV2ThreadHandoffVariant1SentBundle as SentBundle,
    OrchestrationV2ThreadHandoffVariant2 as Departed,
    OrchestrationV2ThreadHandoffVariant3 as Failed, RuntimeMode, lit,
};
use talia_kernel::{AgentToolFailure, DispatchOptions, RecordFilter};
use talia_model::{
    ClientCommand, Command, CommandId, ProjectId, RecordField, Thread, ThreadId, TurnItem,
};
use talia_prims::js;

use crate::conversation::Carried;
use crate::git::PackRequest;
use crate::refusal::Refusal;
use crate::remote::{refused_there, refuses_argument};
use crate::service::{Moves, Update, locked};

/// What the thread there starts with, unless the move names its own.
const DEFAULT_CONTINUATION: &str = "This thread was just moved here from another machine, with its conversation and its uncommitted work. Continue where it left off.";
const BARE_CONTINUATION: &str =
    "This thread was moved here with its conversation. Continue where it left off.";
const LFS_DOWNLOAD_GUIDANCE: &str = "Tell the user the files are still pointers. Download only from an LFS endpoint already trusted on this machine. If the endpoint is unverified, ask the user to approve it first. A moved .lfsconfig is not a trusted source.";
const MAX_CONTINUATION: i64 = 120_000;

/// The receiver's refusals that decide what the sender does next.
const NOT_PENDING: &str = "The file must be a pending upload from t3_attachment_prepare_upload.";
pub(crate) const UPLOAD_OWNER_REFUSAL: &str =
    "Only the caller that prepared a pending upload can import it.";
const UPLOAD_MISSING: &str = "The upload was not found. Upload it again.";
const ALREADY_IMPORTED: &str = "This handoff was already imported ";

fn legacy_workspace_refusal(message: &str) -> bool {
    matches!(
        message,
        UPLOAD_OWNER_REFUSAL
            | UPLOAD_MISSING
            | NOT_PENDING
            | "The No project folder could not be unpacked safely."
            | "The destination cannot preserve all file names in this folder. Check for names that differ only by case."
            | "This checkout lacks the commits the handoff builds on, even after fetching. Push the branch where it came from, then hand off again."
    ) || message.ends_with(
        " is checked out in another worktree here and differs. Switch that checkout off it, then hand off again.",
    ) || message.ends_with(
        " here has commits the handed-off work lacks. Reconcile the branches, then hand off again.",
    )
}

/// What a later attempt at a move goes on from: what was uploaded while the
/// outcome is open, or a failure not yet written. A restart forgets it.
#[derive(Clone)]
pub(crate) struct Uploaded {
    pub bundle: SentBundle,
    pub extras: Vec<Carried>,
    pub lfs: bool,
}

#[derive(Clone)]
pub(crate) struct Recovery {
    pub handoff_id: String,
    pub upload: Option<Uploaded>,
    unwritten: Option<Failed>,
}

struct Attempts {
    recovery: Recovery,
    /// The other side may have the thread.
    uncertain: bool,
    replace_bundle: bool,
}

/// What the other side answered to the import.
struct Imported {
    thread_id: ThreadId,
    created: bool,
}

fn mode_rank(mode: RuntimeMode) -> u8 {
    match mode {
        RuntimeMode::ApprovalRequired => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}

fn access_mode(access: Access) -> Option<RuntimeMode> {
    match access {
        Access::ReadOnly => None,
        Access::ApprovalRequired => Some(RuntimeMode::ApprovalRequired),
        Access::AutoAcceptEdits => Some(RuntimeMode::AutoAcceptEdits),
        Access::Auto => Some(RuntimeMode::Auto),
        Access::FullAccess => Some(RuntimeMode::FullAccess),
    }
}

impl Moves {
    fn scratch_replacement(&self, thread_id: &ThreadId, handoff: &str, scratch: &str) -> String {
        format!("command:handoff:{thread_id}:{handoff}:replace-scratch:{scratch}")
    }

    async fn set_departing(
        &self,
        thread_id: &ThreadId,
        handoff: Departing,
        step: &str,
    ) -> Result<(), Refusal> {
        self.set_handoff(Update {
            thread_id,
            expected: Some("departing"),
            handoff: Some(Handoff::Variant1(Box::new(handoff))),
            step,
            clearing: None,
            accept_request_id: None,
        })
        .await
    }

    /// Ends a move as failed. An agent whose request the user accepted ended
    /// its turn to wait for the move, so it is woken with the reason.
    pub async fn fail_move(
        &self,
        thread_id: &ThreadId,
        expected: &'static str,
        failed: Failed,
    ) -> Result<(), Refusal> {
        self.set_handoff(Update {
            thread_id,
            expected: Some(expected),
            handoff: Some(Handoff::Variant3(failed.clone())),
            step: "failed",
            clearing: None,
            accept_request_id: None,
        })
        .await?;
        if let Err(error) = self.tell_agent(thread_id, &failed).await {
            tracing::warn!(%thread_id, %error, "the agent was not told its move failed");
        }
        Ok(())
    }

    async fn tell_agent(&self, thread_id: &ThreadId, failed: &Failed) -> Result<(), Refusal> {
        let handoff_id = failed.handoff_id.as_str();
        let filter = RecordFilter {
            turn_item_types: Some(vec!["handoff_request"]),
            message_roles: Some(Vec::new()),
            ..RecordFilter::default()
        };
        let records = self
            .records(thread_id, &[RecordField::TurnItems], filter)
            .await
            .map_err(|error| Refusal::no_thread(thread_id.as_str(), &error))?;
        let asked = records.turn_items.iter().any(|item| match item {
            TurnItem::HandoffRequest(card) => {
                let accepted = card.accepted_handoff_id.as_ref().and_then(Option::as_ref);
                accepted.is_some_and(|it| it.as_str() == handoff_id) && card.failure.is_some()
            }
            _ => false,
        });
        let gone = records.thread.archived_at.is_some() || records.thread.deleted_at.is_some();
        if !asked || gone {
            return Ok(());
        }
        let (label, error) = (&failed.label, &failed.last_error);
        let message = json!({
            "type": "message.dispatch",
            "commandId": format!("command:handoff:{thread_id}:{handoff_id}:tell-agent"),
            "threadId": thread_id,
            "messageId": format!("message:handoff-failed:{handoff_id}"),
            "text": format!(
                "The user accepted moving this thread to {label}, but the move failed: {error} The thread stays here."
            ),
            "notification": {
                "source": { "kind": "background_task" },
                "outcome": "failed",
                "summary": format!("Could not move to {label}"),
            },
            "attachments": [],
            "dispatchMode": { "type": "queue_after_active" },
            "createdBy": "agent",
            "creationSource": "server",
        });
        let command = serde_json::from_value::<ClientCommand>(message)
            .map_err(|error| Refusal::failed(error.to_string()))?;
        let dispatcher = self.services.dispatcher.get();
        dispatcher
            .dispatch(Command::from(command), DispatchOptions::default())
            .await
            .map_err(|error| Refusal::dispatch(&error))?;
        Ok(())
    }

    /// The thread's mode there: its own, lowered to the most its link allows.
    /// The other environment refuses a broader one, which would fail the move.
    async fn mode_within_link(&self, environment: &str, mode: RuntimeMode) -> RuntimeMode {
        let link = match self.linked() {
            Ok(linked) => linked.find(environment).await.ok().flatten(),
            Err(_) => None,
        };
        match link.and_then(|link| access_mode(link.access)) {
            Some(most) if mode_rank(mode) > mode_rank(most) => most,
            _ => mode,
        }
    }

    /// Asks the other environment for a signed address for one file.
    async fn prepare_there(
        &self,
        thread: &Thread,
        environment: &str,
        name: String,
        mime: &str,
        size: usize,
    ) -> Result<(String, String), Refusal> {
        let arguments = json!({
            "upload": { "type": "file", "name": name, "mimeType": mime, "sizeBytes": size },
        });
        let prepared = self
            .ask(
                thread,
                environment,
                "t3_attachment_prepare_upload",
                arguments,
            )
            .await
            .map_err(|failure| refused_there(&failure))?;
        let field = |name: &str| {
            let value = prepared[name].as_str().map(str::to_owned);
            value.ok_or_else(|| Refusal::failed("The linked environment gave no upload address."))
        };
        Ok((field("attachmentId")?, field("relativeUrl")?))
    }

    async fn send_there(
        &self,
        environment: &str,
        relative_url: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> Result<(), Refusal> {
        let sent = self
            .linked()?
            .upload(environment, relative_url, mime, bytes)
            .await
            .map_err(|failure| Refusal::failed(failure.message))?;
        let (status, detail) = sent;
        if status == 204 {
            return Ok(());
        }
        // The route answers a refusal with its reason as text.
        let detail = js::trim(&detail);
        let detail = if detail.is_empty() {
            ".".to_owned()
        } else {
            format!(": {}", js::slice(detail, 0, Some(300)))
        };
        Err(Refusal::failed(format!(
            "The linked environment refused the upload (HTTP {status}){detail}"
        )))
    }

    /// Packs and sends the thread's No project folder. `replacing` is the
    /// departing handoff to remember the new upload on, before it is sent: a
    /// shutdown can lose the reply to a stored archive.
    async fn upload_scratch(
        &self,
        thread: &Thread,
        handoff: &Departing,
        replacing: bool,
    ) -> Result<String, Refusal> {
        let environment = handoff.environment_id.as_str();
        let projects = self.services.projects.get();
        let root = projects.workspace_root(&thread.project_id).await;
        let root = root
            .ok()
            .flatten()
            .ok_or_else(|| Refusal::refused("The No project folder is unavailable."))?;
        let folder = thread.worktree_path.as_ref().map(|it| it.as_str());
        let imported = self.services.imported.get().and_then(|it| it.home());
        let imported = imported.map(|home| home.join("scratch"));
        let archive = crate::scratch::pack(root, imported, folder.map(str::to_owned)).await?;
        let (attachment_id, url) = self
            .prepare_there(
                thread,
                environment,
                "scratch.tar".to_owned(),
                "application/x-tar",
                archive.len(),
            )
            .await?;
        if replacing {
            let sent_scratch = attachment_id
                .as_str()
                .try_into()
                .map_err(|_| Refusal::failed("The linked environment gave no upload address."))?;
            let next = Departing {
                confirming_import: Some(lit::True),
                sent_scratch: Some(sent_scratch),
                ..handoff.clone()
            };
            let step = format!("replace-scratch:{attachment_id}");
            self.set_departing(&thread.id, next, &step).await?;
        }
        self.send_there(environment, &url, "application/x-tar", archive)
            .await?;
        Ok(attachment_id)
    }

    async fn attempt(
        &self,
        thread: &Thread,
        handoff: &Departing,
        state: &mut Attempts,
    ) -> Result<Imported, Refusal> {
        let thread_id = &thread.id;
        let environment = handoff.environment_id.as_str();
        let handoff_name = handoff.handoff_id.as_str();
        let confirming = handoff.confirming_import.is_some();
        let project_id: Option<ProjectId> = match &handoff.sent_scratch {
            Some(_) => None,
            None => match handoff.project_id.clone().flatten() {
                Some(id) => Some(id),
                None => self.destination(thread, environment, None).await?,
            },
        };
        let projects = self.services.projects.get();
        let root = projects.workspace_root(&thread.project_id).await;
        let root = root.ok().flatten();
        let cwd = thread
            .worktree_path
            .as_ref()
            .map(|it| it.as_str().to_owned())
            .or_else(|| root.clone());
        let subagents = self.subagents(thread_id).await;
        let requested = self.requested_branches(thread, &subagents, handoff_name, cwd.as_deref());
        // The saved bundle can outlive its checkout. Only extra branches need
        // commit ids missing from the saved state: confirm before rebuilding.
        let saved = match state.replace_bundle || state.recovery.upload.is_some() {
            true => None,
            false => handoff.sent_bundle.clone(),
        };
        let confirm_only = saved.is_some() && !requested.is_empty();
        let mut scratch = handoff.sent_scratch.as_ref().map(ToString::to_string);
        if project_id.is_none() && scratch.is_none() {
            scratch = Some(self.upload_scratch(thread, handoff, false).await?);
        }
        if state.replace_bundle && cwd.is_none() {
            return Err(Refusal::refused(
                "The checkout for this move is unavailable.",
            ));
        }
        let packs = project_id.is_some() && saved.is_none() && state.recovery.upload.is_none();
        if let (true, Some(cwd)) = (packs, &cwd) {
            let request = PackRequest {
                thread,
                cwd,
                handoff_id: handoff_name,
                confirming,
                extras: requested,
            };
            let packed = self.pack(request).await?;
            if state.replace_bundle {
                state.uncertain = true;
            }
            let name = format!("{}.bundle", js::slice(&packed.snapshot, 0, Some(12)));
            let mime = "application/x-git-bundle";
            let size = packed.bytes.len();
            let (attachment_id, url) = self
                .prepare_there(thread, environment, name, mime, size)
                .await?;
            self.send_there(environment, &url, mime, packed.bytes)
                .await?;
            let bundle = json!({
                "attachmentId": attachment_id,
                "branch": packed.branch,
                "tip": packed.tip,
                "snapshot": packed.snapshot,
            });
            let bundle = serde_json::from_value::<SentBundle>(bundle)
                .map_err(|error| Refusal::failed(error.to_string()))?;
            state.recovery.upload = Some(Uploaded {
                bundle,
                extras: packed.extras,
                lfs: packed.lfs,
            });
        }
        // Save a reusable replacement before import, even on a retry of a
        // failed state write. Extra branches still need their snapshot ids.
        if let Some(upload) = &state.recovery.upload {
            let sent = handoff.sent_bundle.as_ref().map(|it| &it.attachment_id);
            if confirming && upload.extras.is_empty() && sent != Some(&upload.bundle.attachment_id)
            {
                let next = Departing {
                    sent_bundle: Some(upload.bundle.clone()),
                    ..handoff.clone()
                };
                let step = format!("replace-bundle:{}", upload.bundle.attachment_id);
                self.set_departing(thread_id, next, &step).await?;
            }
        }
        let bundle = match &state.recovery.upload {
            Some(upload) => Some(upload.bundle.clone()),
            None => match saved.clone() {
                Some(mut saved) if confirm_only => {
                    saved.attachment_id = "confirm-only"
                        .try_into()
                        .map_err(|_| Refusal::failed("The bundle has no id."))?;
                    Some(saved)
                }
                other => other,
            },
        };
        let extras = state
            .recovery
            .upload
            .as_ref()
            .map(|it| it.extras.clone())
            .unwrap_or_default();
        let subagent_branches: Vec<Value> = extras
            .iter()
            .filter_map(|extra| {
                let commit = extra.commit.as_ref()?;
                Some(json!({ "branch": extra.branch, "commit": commit }))
            })
            .collect();
        let continuation = match handoff.continuation_prompt.clone().flatten() {
            Some(prompt) => prompt,
            None if bundle.is_none() && scratch.is_none() => BARE_CONTINUATION.to_owned(),
            None => DEFAULT_CONTINUATION.to_owned(),
        };
        let lfs = state.recovery.upload.as_ref().is_some_and(|it| it.lfs);
        let notice = if saved.is_some() {
            format!(
                " If the moved checkout or its subagent branches contain Git LFS pointers, follow this guidance. {LFS_DOWNLOAD_GUIDANCE}"
            )
        } else if lfs {
            format!(" Git LFS files in this checkout arrived as pointers. {LFS_DOWNLOAD_GUIDANCE}")
        } else if extras.iter().any(|it| it.commit.is_some() && it.lfs) {
            format!(
                " Some moved subagent branches contain Git LFS pointers. {LFS_DOWNLOAD_GUIDANCE}"
            )
        } else {
            String::new()
        };
        let room = MAX_CONTINUATION - i64::try_from(js::utf16_len(&notice)).unwrap_or_default();
        let here = self.environment_id().await?;
        let mode = self
            .mode_within_link(environment, thread.runtime_mode)
            .await;
        let mut arguments = Map::new();
        arguments.insert(
            "source".into(),
            json!({ "environmentId": here, "threadId": thread_id, "handoffId": handoff_name }),
        );
        if scratch.is_none()
            && let Some(project_id) = &project_id
        {
            arguments.insert("projectId".into(), json!(project_id));
        }
        arguments.insert("title".into(), json!(thread.title));
        arguments.insert("modelSelection".into(), json!(thread.model_selection));
        arguments.insert("runtimeMode".into(), json!(mode));
        arguments.insert("interactionMode".into(), json!(thread.interaction_mode));
        let messages = self
            .conversation(thread_id, subagents.reports(&extras))
            .await?;
        arguments.insert("messages".into(), Value::Array(messages));
        let prompt = format!("{}{notice}", js::slice(&continuation, 0, Some(room)));
        arguments.insert("continuationPrompt".into(), json!(prompt));
        if !subagent_branches.is_empty() {
            arguments.insert("subagentBranches".into(), Value::Array(subagent_branches));
        }
        if let Some(bundle) = &bundle {
            arguments.insert("bundle".into(), json!(bundle));
        }
        // Persist the fence before sending an import whose reply may be lost.
        if !confirming {
            let mut next = Departing {
                confirming_import: Some(lit::True),
                ..handoff.clone()
            };
            if let Some(bundle) = &bundle {
                next.sent_bundle = Some(bundle.clone());
            }
            if let Some(scratch) = &scratch {
                next.sent_scratch = Some(
                    scratch
                        .as_str()
                        .try_into()
                        .map_err(|_| Refusal::failed("The archive has no id."))?,
                );
            }
            self.set_departing(thread_id, next, "confirming-import")
                .await?;
        }
        let send = Sending {
            thread,
            environment,
            arguments: &arguments,
            confirming,
        };
        let mut reply = self.import_there(&send, scratch.as_deref()).await;
        // The receiver forgets pending upload owners on restart. A lost reply
        // alone must still confirm the saved upload.
        if let (Some(sent), Err(failure)) = (&scratch, &reply)
            && matches!(failure.code, "invalid_request" | "thread_not_found")
            && failure.message == UPLOAD_OWNER_REFUSAL
        {
            let id = self.scratch_replacement(thread_id, handoff_name, sent);
            let id = CommandId::new(id).map_err(|error| Refusal::failed(error.to_string()))?;
            let sink = self.services.sink.get();
            let replaced = sink.receipt(&id).await;
            let replaced = replaced.map_err(|error| Refusal::failed(error.to_string()))?;
            let missing = failure.code == "thread_not_found";
            if replaced.is_some() {
                state.uncertain = !missing;
                return Err(refused_there(failure));
            }
            match self.upload_scratch(thread, handoff, true).await {
                Ok(replacement) => scratch = Some(replacement),
                Err(error) => {
                    state.uncertain = confirming && !missing;
                    return Err(error);
                }
            }
            reply = self.import_there(&send, scratch.as_deref()).await;
        }
        let failure = match reply {
            Ok(imported) => return Ok(imported),
            Err(failure) => failure,
        };
        let code = failure.code;
        let lost = if confirm_only {
            failure.message == NOT_PENDING
        } else {
            failure.message == UPLOAD_OWNER_REFUSAL || failure.message == UPLOAD_MISSING
        };
        if bundle.is_some() && matches!(code, "thread_not_found" | "invalid_request") && lost {
            state.recovery.upload = None;
            // Only a confirmed miss lets a missing checkout end the move.
            state.uncertain = state.replace_bundle || !confirming || code != "thread_not_found";
            state.replace_bundle = true;
            return Err(refused_there(&failure));
        }
        if code != "orchestration_error" {
            // On a retry even a peer's invalid_request can precede its lookup.
            state.uncertain = failure.message.starts_with(ALREADY_IMPORTED)
                || (confirming && code != "thread_not_found");
            return Err(refused_there(&failure));
        }
        state.uncertain = true;
        let again = self.import_there(&send, scratch.as_deref()).await;
        again.map_err(|_| refused_there(&failure))
    }

    /// `t3_thread_import` there, with the thread's group where it is known.
    async fn send_import(
        &self,
        send: &Sending<'_>,
        arguments: Map<String, Value>,
    ) -> Result<Value, AgentToolFailure> {
        let call = |arguments: Map<String, Value>| {
            self.ask(
                send.thread,
                send.environment,
                "t3_thread_import",
                Value::Object(in_schema_order(arguments)),
            )
        };
        let Some(Some(group)) = &send.thread.group else {
            return call(arguments).await;
        };
        let mut grouped = arguments.clone();
        grouped.insert("group".into(), json!(group));
        match call(grouped).await {
            Err(failure)
                if refuses_argument(&failure, "group")
                    && !refuses_argument(&failure, "subagentBranches") =>
            {
                call(arguments).await
            }
            other => other,
        }
    }

    async fn import_there(
        &self,
        send: &Sending<'_>,
        scratch: Option<&str>,
    ) -> Result<Imported, AgentToolFailure> {
        let mut arguments = send.arguments.clone();
        if let Some(scratch) = scratch {
            arguments.insert("scratch".into(), json!(scratch));
        }
        let failure = match self.send_import(send, arguments.clone()).await {
            Ok(reply) => return imported(&reply),
            Err(failure) => failure,
        };
        // Older importers treated a failed lookup as absence. Their workspace
        // refusals need an independent read of this exact move before the
        // thread is released here.
        if !send.confirming
            || failure.code != "invalid_request"
            || failure.message.starts_with(ALREADY_IMPORTED)
        {
            return Err(failure);
        }
        if !legacy_workspace_refusal(&failure.message) {
            // Git and submodule failures have variable messages. An id that is
            // not pending can confirm an import but not prepare a checkout.
            let Some(bundle) = arguments.get("bundle").filter(|it| it.is_object()) else {
                return Err(failure);
            };
            let mut bundle = bundle.clone();
            bundle["attachmentId"] = json!("confirm-only");
            let mut probe = arguments.clone();
            probe.insert("bundle".into(), bundle);
            match self.send_import(send, probe).await {
                Ok(reply) => return imported(&reply),
                Err(probe) if probe.code == "invalid_request" && probe.message == NOT_PENDING => {}
                Err(_) => return Err(failure),
            }
        }
        let source = &send.arguments["source"];
        let part = |name: &str| source[name].as_str().unwrap_or_default();
        let id = crate::receive::imported_thread_id(
            part("environmentId"),
            part("threadId"),
            part("handoffId"),
        );
        let arguments = json!({ "threadId": id, "limit": 1, "runLimit": 1 });
        let read = self
            .ask(send.thread, send.environment, "t3_thread_read", arguments)
            .await;
        let missing = read.is_err_and(|read| {
            read.code == "thread_not_found"
                && read.message == format!("Thread {id} is no longer available.")
        });
        Err(AgentToolFailure {
            code: if missing {
                "thread_not_found"
            } else {
                "orchestration_error"
            },
            message: failure.message,
        })
    }

    /// One run at the move of a thread that is `departing`. `None` when another
    /// run is on it; else the thread's handoff afterwards.
    async fn depart_once(&self, thread: &Thread, handoff: &Departing) -> Result<Handoff, Refusal> {
        let thread_id = &thread.id;
        let name = handoff.handoff_id.as_str();
        let previous = locked(&self.recovering).get(thread_id).cloned();
        let recovery = previous
            .filter(|it| it.handoff_id == name)
            .unwrap_or_else(|| Recovery {
                handoff_id: name.to_owned(),
                upload: None,
                unwritten: None,
            });
        if let Some(failed) = recovery.unwritten {
            let refused = Refusal::refused(failed.last_error.clone());
            self.fail_move(thread_id, "departing", failed).await?;
            locked(&self.recovering).remove(thread_id);
            return Err(refused);
        }
        let mut state = Attempts {
            recovery,
            uncertain: handoff.confirming_import.is_some(),
            replace_bundle: false,
        };
        let mut result = self.attempt(thread, handoff, &mut state).await;
        // Replace once per sweep. On the first send the next sweep must read
        // the persisted fence.
        if state.replace_bundle && handoff.confirming_import.is_some() {
            result = self.attempt(thread, handoff, &mut state).await;
        }
        let keep = |moves: &Moves| {
            locked(&moves.recovering).insert(thread_id.clone(), state.recovery.clone());
        };
        let forget = |moves: &Moves| {
            let mut recovering = locked(&moves.recovering);
            if recovering
                .get(thread_id)
                .is_some_and(|it| it.handoff_id == name)
            {
                recovering.remove(thread_id);
            }
        };
        let imported = match result {
            Ok(imported) => imported,
            Err(error) => {
                if state.uncertain {
                    keep(self);
                    return Err(error);
                }
                let failed = Failed {
                    state: lit::Failed,
                    handoff_id: handoff.handoff_id.clone(),
                    environment_id: handoff.environment_id.clone(),
                    label: handoff.label.clone(),
                    last_error: error.message.clone(),
                };
                // Should the write fail, the sweep writes it. Asking the other
                // side again would not do: it would be a confirm, and the same
                // refusal would then say nothing about the move.
                let unwritten = Recovery {
                    unwritten: Some(failed.clone()),
                    ..state.recovery.clone()
                };
                locked(&self.recovering).insert(thread_id.clone(), unwritten);
                self.fail_move(thread_id, "departing", failed).await?;
                forget(self);
                return Err(error);
            }
        };
        let departed = Handoff::Variant2(Departed {
            state: lit::Departed,
            handoff_id: handoff.handoff_id.clone(),
            environment_id: handoff.environment_id.clone(),
            label: handoff.label.clone(),
            thread_id: imported.thread_id,
        });
        // Should the write fail, the next run asks again with what was sent.
        keep(self);
        self.set_handoff(Update {
            thread_id,
            expected: Some("departing"),
            handoff: Some(departed.clone()),
            step: "departed",
            clearing: None,
            accept_request_id: None,
        })
        .await?;
        forget(self);
        // Either upload may have landed before a reply was lost. Only now can
        // the other be discarded.
        let original = handoff.sent_bundle.as_ref().map(|it| &it.attachment_id);
        let rebuilt = state
            .recovery
            .upload
            .as_ref()
            .map(|it| &it.bundle.attachment_id);
        if let (Some(original), Some(rebuilt)) = (original, rebuilt)
            && original != rebuilt
        {
            let mut unused = vec![original.to_string()];
            if !imported.created {
                unused.push(rebuilt.to_string());
            }
            let moves = self.clone();
            let thread = thread.clone();
            let environment = handoff.environment_id.to_string();
            self.tasks.spawn(async move {
                for attachment_id in unused {
                    let arguments = json!({ "attachmentId": attachment_id });
                    let discard = "t3_attachment_discard";
                    let done = moves.ask(&thread, &environment, discard, arguments).await;
                    if let Err(failure) = done {
                        tracing::debug!(message = %failure.message, "an upload stayed there");
                    }
                }
            });
        }
        Ok(departed)
    }

    /// Moves a thread that is `departing`. A turn ending mid-move, or the
    /// startup sweep, would otherwise pack and send a second time.
    pub async fn depart(&self, thread_id: &ThreadId) -> Result<Option<Handoff>, Refusal> {
        let thread = self.thread(thread_id).await?;
        let handoff = thread.handoff.clone().flatten();
        let Some(Handoff::Variant1(mut handoff)) = handoff else {
            locked(&self.recovering).remove(thread_id);
            return Ok(handoff);
        };
        // A folder without a project is written as `null`, and read as none.
        handoff.project_id = handoff.project_id.take().filter(Option::is_some);
        let name = handoff.handoff_id.to_string();
        if !locked(&self.departing).insert(name.clone()) {
            return Ok(None);
        }
        let _guard = Departures {
            moves: self,
            handoff_id: &name,
        };
        self.depart_once(&thread, &handoff).await.map(Some)
    }
}

/// Takes the handoff out of the ones being sent, however the run ends.
struct Departures<'a> {
    moves: &'a Moves,
    handoff_id: &'a str,
}

impl Drop for Departures<'_> {
    fn drop(&mut self) {
        locked(&self.moves.departing).remove(self.handoff_id);
    }
}

/// The fields of `OrchestratorMcpThreadImportInput` in the order upstream's
/// encoding sends them.
const IMPORT_FIELDS: [&str; 14] = [
    "group",
    "source",
    "projectId",
    "scratch",
    "title",
    "modelSelection",
    "runtimeMode",
    "interactionMode",
    "worktreePath",
    "branch",
    "bundle",
    "subagentBranches",
    "messages",
    "continuationPrompt",
];

fn in_schema_order(mut arguments: Map<String, Value>) -> Map<String, Value> {
    IMPORT_FIELDS
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), arguments.remove(*name)?)))
        .collect()
}

/// An import to send, maybe more than once.
struct Sending<'a> {
    thread: &'a Thread,
    environment: &'a str,
    arguments: &'a Map<String, Value>,
    confirming: bool,
}

fn imported(reply: &Value) -> Result<Imported, AgentToolFailure> {
    let thread_id = reply["threadId"].as_str();
    let thread_id = thread_id.and_then(|id| ThreadId::new(id).ok());
    let thread_id = thread_id.ok_or_else(|| AgentToolFailure {
        code: "orchestration_error",
        message: "The linked environment answered without a thread.".to_owned(),
    })?;
    Ok(Imported {
        thread_id,
        created: reply["created"] == json!(true),
    })
}
