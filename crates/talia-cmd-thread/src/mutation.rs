//! The common path of every command that changes an existing thread
//! (`dispatchThreadMutation`, `Orchestrator.ts:5293-7057`): the refusals, the
//! checks, the event, and what follows from it.

use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CreationSource as CreationSource,
};
use talia_kernel::{Decide, DispatchError, EffectRequest, TitleKind};
use talia_model::{
    ClientCommand, Command, EventBody, EventDraft, ProviderDriverKind, ProviderSession,
    ProviderSessionDetached, ProviderSessionId, ProviderThread, RecordField, RunStatus, Thread,
    Timestamp,
};
use talia_rules::is_active_run;

use crate::helpers::{load_thread, refuse, unbuilt_what, value};
use crate::updates::{self, Computed};
use crate::{Services, archive, checks, group, model, tools};

/// Who asked: the client, or an archive that takes a side chat with it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Client,
    SideChat,
}

pub(crate) async fn mutate(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    client: &ClientCommand,
    origin: Origin,
) -> Result<(), DispatchError> {
    let thread_id = command.thread_id().clone();
    let thread = load_thread(cx, &thread_id).await?;
    refusals(cx, command, client, &thread).await?;
    // A group the thread already has changes nothing.
    if let ClientCommand::ThreadGroupSet(set) = client
        && !group::changes(services, cx, command, set, &thread)?
    {
        return Ok(());
    }

    let archived = match client {
        ClientCommand::ThreadArchive(_) => {
            let records = archive::load(cx, &thread_id).await?;
            if records
                .subagents
                .iter()
                .any(crate::work::is_running_delegated_task)
            {
                // A side chat with work of its own simply stays.
                return match origin {
                    Origin::SideChat => Ok(()),
                    Origin::Client => Err(refuse(
                        cx,
                        command,
                        format!(
                            "Thread {thread_id} has running delegated tasks. Wait for them or cancel them before archiving."
                        ),
                    )),
                };
            }
            Some(records)
        }
        _ => None,
    };

    let mut computed = Computed::default();
    checks::before_update(cx, command, client).await?;

    let workspace_changed = matches!(client, ClientCommand::ThreadMetadataUpdate(update)
    if update.worktree_path.as_ref().is_some_and(|path| {
        path.as_ref().map(|path| path.as_str()) != thread.worktree_path.as_ref().map(|path| path.as_str())
    }));
    let tools_changed = matches!(client, ClientCommand::ThreadToolOverridesSet(set)
        if !tools::same_switches(value(&thread.tool_overrides), &set.tool_overrides));
    let changes = Changes {
        workspace: workspace_changed,
        tools: tools_changed,
    };
    let detach = sessions_to_detach(services, cx, command, client, changes).await?;

    let now = cx.now();
    if tools_changed {
        tools::refuse_unfinished_work(cx, command).await?;
    }
    checks::at_time(cx, command, client, &thread, now, &mut computed).await?;
    if let ClientCommand::ThreadGroupSet(set) = client {
        computed.group_snoozed_until =
            group::joined_snooze(services, cx, command, set, &thread, now).await?;
    }

    let updated = updates::apply(&thread, client, now, &computed);
    cx.emit(
        EventDraft::new(thread_id.clone(), now, event_of(client, &thread, &updated))
            .instance(updated.provider_instance_id.clone()),
    );
    // Upstream releases the files waiting in a guest share; that is not built.
    if matches!(client, ClientCommand::ThreadArchive(_)) && value(&thread.guest_share).is_some() {
        return Err(unbuilt_what(cx, command, "Archiving a shared thread"));
    }

    if let Some(apply) = detach.apply_model_selection {
        cx.effect(command, "provider-session.apply-model-selection", apply);
    }
    if updated.title != thread.title
        && matches!(
            client,
            ClientCommand::ThreadMetadataUpdate(_)
                | ClientCommand::ThreadTitleRegenerationComplete(_)
        )
    {
        cx.effect(
            command,
            "provider-session.apply-thread-title",
            EffectRequest::ApplyThreadTitle {
                title: updated.title.to_string(),
            },
        );
    }
    if let ClientCommand::ThreadMetadataUpdate(update) = client
        && value(&update.regenerate_title) == Some(&true)
    {
        cx.effect(
            command,
            "thread-title.generate",
            EffectRequest::TitleGenerate {
                kind: TitleKind::Regenerate,
            },
        );
    }
    if let Some(records) = archived {
        archive::end_work(cx, &thread_id, records, now).await?;
    }
    if matches!(
        client,
        ClientCommand::ThreadArchive(_) | ClientCommand::ThreadSettle(_)
    ) {
        archive::close_link_requests(cx, &thread_id, now).await?;
    }
    for session in detach.live {
        if cx.auto_settle && keeps_for_follow_up(services, &thread, &session) {
            continue;
        }
        let reason = match client {
            ClientCommand::ThreadArchive(_) => "Thread archived.",
            ClientCommand::ThreadSettle(_) => "Thread settled.",
            _ if workspace_changed => "Workspace changed.",
            ClientCommand::ThreadRuntimeModeSet(_) => "Runtime mode changed.",
            ClientCommand::ThreadToolOverridesSet(_) => "Tools changed.",
            _ => "Provider or model selection changed.",
        };
        let revoke = matches!(client, ClientCommand::ThreadArchive(_));
        detach_session(cx, command, &session, reason, revoke, now);
    }
    if matches!(client, ClientCommand::ThreadArchive(_)) {
        cx.effect(command, "terminal.cleanup", EffectRequest::TerminalCleanup);
    }
    Ok(())
}

/// A delegate settles as soon as its parent has the result. The session stays
/// for a follow-up's background compaction until it is idle for long, as when
/// the finished task is released (`talia-cmd-delegation`).
fn keeps_for_follow_up(services: &Services, thread: &Thread, session: &ProviderSession) -> bool {
    let child = thread.lineage.relationship_to_parent == Some(Relationship::Subagent);
    let delegated = child || matches!(thread.delegated_from, Some(Some(_)));
    let native = child && thread.creation_source == CreationSource::Provider;
    delegated
        && !native
        && services.compactions.get().is_some_and(|held| {
            held.for_follow_up(&session.id, thread.active_provider_thread_id.as_ref())
        })
}

/// The refusals that only need the thread.
async fn refusals(
    cx: &Decide<'_>,
    command: &Command,
    client: &ClientCommand,
    thread: &Thread,
) -> Result<(), DispatchError> {
    let id = command.thread_id();
    let no = |why: String| Err(refuse(cx, command, why));
    if thread.deleted_at.is_some() {
        return no(format!("Thread {id} is deleted."));
    }
    if let ClientCommand::ThreadMetadataUpdate(update) = client {
        if let Some(expected) = &update.expected_worktree_path
            && expected.as_ref().map(|path| path.as_str())
                != thread.worktree_path.as_ref().map(|path| path.as_str())
        {
            return no(format!(
                "Thread {id} worktree changed before the metadata update could be applied."
            ));
        }
        if let Some(expected) = &update.expected_branch
            && *expected != thread.branch
        {
            return no(format!(
                "Thread {id} branch changed before the metadata update could be applied."
            ));
        }
        if value(&update.expected_empty) == Some(&true) {
            let records = cx
                .records(
                    id,
                    &[RecordField::Runs, RecordField::Messages],
                    Default::default(),
                )
                .await?;
            if !records.runs.is_empty() || !records.messages.is_empty() {
                return no(format!("Thread {id} is no longer empty."));
            }
        }
        if update.linked_pull_request.is_some() {
            return Err(unbuilt_what(cx, command, "Linking a pull request"));
        }
    }
    let archived = thread.archived_at.is_some();
    match client {
        ClientCommand::ThreadArchive(_) if archived => {
            no(format!("Thread {id} is already archived."))
        }
        ClientCommand::ThreadUnarchive(_) if !archived => {
            no(format!("Thread {id} is not archived."))
        }
        ClientCommand::ThreadSettle(_)
        | ClientCommand::ThreadUnsettle(_)
        | ClientCommand::ThreadSnooze(_)
        | ClientCommand::ThreadUnsnooze(_)
        | ClientCommand::ThreadAutoSettleSet(_)
        | ClientCommand::ThreadPin(_)
        | ClientCommand::ThreadUnpin(_)
        | ClientCommand::ThreadPinReorder(_)
        | ClientCommand::ThreadActiveReorder(_)
            if archived =>
        {
            no(format!("Thread {id} is archived."))
        }
        ClientCommand::ThreadPinReorder(_) if value(&thread.pinned_at).is_none() => no(format!(
            "Thread {id} is not pinned and cannot be reordered."
        )),
        ClientCommand::ThreadActiveReorder(_)
            if value(&thread.pinned_at).is_some()
                || thread.settled_override
                    == Some(talia_contracts::OrchestrationV2AppThreadSettledOverride::Settled) =>
        {
            no(format!(
                "Thread {id} is not active and cannot be reordered."
            ))
        }
        _ => Ok(()),
    }
}

fn event_of(client: &ClientCommand, before: &Thread, updated: &Thread) -> EventBody {
    let thread = Box::new(updated.clone());
    match client {
        ClientCommand::ThreadArchive(_) => EventBody::ThreadArchived(thread),
        ClientCommand::ThreadUnarchive(_) => EventBody::ThreadUnarchived(thread),
        ClientCommand::ThreadSettle(_) => EventBody::ThreadSettled(thread),
        ClientCommand::ThreadUnsettle(_) => EventBody::ThreadUnsettled(thread),
        ClientCommand::ThreadSnooze(_) => EventBody::ThreadSnoozed(thread),
        ClientCommand::ThreadUnsnooze(_) => EventBody::ThreadUnsnoozed(thread),
        ClientCommand::ThreadAutoSettleSet(_) => EventBody::ThreadAutoSettleSet(thread),
        ClientCommand::ThreadPin(_) => EventBody::ThreadPinned(thread),
        ClientCommand::ThreadUnpin(_) => EventBody::ThreadUnpinned(thread),
        ClientCommand::ThreadPinReorder(_) => EventBody::ThreadPinReordered(thread),
        ClientCommand::ThreadActiveReorder(_) => EventBody::ThreadActiveReordered(thread),
        // Like a tag, a group is organization and not activity.
        ClientCommand::ThreadTagSet(_) | ClientCommand::ThreadGroupSet(_) => {
            EventBody::ThreadTagsUpdated(thread)
        }
        ClientCommand::ThreadToolOverridesSet(_) => EventBody::ThreadToolOverridesUpdated(thread),
        ClientCommand::ThreadMarkUnread(_) => EventBody::ThreadMarkedUnread(thread),
        ClientCommand::ThreadRuntimeModeSet(_) => EventBody::ThreadRuntimeModeUpdated(thread),
        ClientCommand::ThreadInteractionModeSet(_) => {
            EventBody::ThreadInteractionModeUpdated(thread)
        }
        ClientCommand::ThreadModelSelectionSet(_) => {
            if before.provider_instance_id == updated.provider_instance_id {
                EventBody::ThreadModelSelectionUpdated(thread)
            } else {
                EventBody::ThreadProviderSwitched(thread)
            }
        }
        ClientCommand::ProviderSwitch(_) => EventBody::ThreadProviderSwitched(thread),
        _ => EventBody::ThreadMetadataUpdated(thread),
    }
}

#[derive(Default)]
struct Detach {
    /// Sessions with a process that the command ends.
    live: Vec<ProviderSession>,
    /// The effect that hands a new model to the running turn's session.
    apply_model_selection: Option<EffectRequest>,
}

/// What the command changes of what a session was opened with.
#[derive(Clone, Copy)]
struct Changes {
    /// The folder it works in.
    workspace: bool,
    /// The thread's own switches of its tools.
    tools: bool,
}

/// Which sessions the command ends, and the refusals that protect their work.
async fn sessions_to_detach(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    client: &ClientCommand,
    changes: Changes,
) -> Result<Detach, DispatchError> {
    let every_session = matches!(
        client,
        ClientCommand::ThreadArchive(_) | ClientCommand::ThreadSettle(_)
    ) || changes.workspace
        || changes.tools;
    let selection = match client {
        ClientCommand::ThreadModelSelectionSet(set) => Some(&set.model_selection),
        ClientCommand::ProviderSwitch(switch) => Some(&switch.model_selection),
        _ => None,
    };
    if !every_session
        && selection.is_none()
        && !matches!(client, ClientCommand::ThreadRuntimeModeSet(_))
    {
        return Ok(Detach::default());
    }
    let id = command.thread_id();
    let mut records = cx
        .records(
            id,
            &[RecordField::ProviderSessions, RecordField::ProviderThreads],
            Default::default(),
        )
        .await?;
    let sessions = &mut records.provider_sessions;
    sessions.sort_by(|a, b| (a.updated_at, a.id.as_str()).cmp(&(b.updated_at, b.id.as_str())));

    let sessions = &records.provider_sessions;

    let mut detach = Detach::default();
    let ids: Vec<ProviderSessionId> = match (client, selection) {
        _ if every_session => sessions.iter().map(|session| session.id.clone()).collect(),
        (ClientCommand::ThreadRuntimeModeSet(_), _) => sessions
            .iter()
            .filter(|session| {
                !session
                    .capabilities
                    .sessions
                    .supports_runtime_mode_switch_in_session
            })
            .map(|session| session.id.clone())
            .collect(),
        (_, Some(selection)) => {
            let plan = model::plan(services, cx, command, &records, selection).await?;
            if plan.instance_changed || !plan.releases.is_empty() {
                refuse_during_rewind(cx, command).await?;
                let runs = cx
                    .records(id, &[RecordField::Runs], Default::default())
                    .await?;
                if runs.runs.iter().any(is_active_run) {
                    return Err(DispatchError::SelectionBusy {
                        command_id: command.command_id().clone(),
                        thread_id: id.clone(),
                    });
                }
            // A switch hands nothing to the turn that runs.
            } else if matches!(client, ClientCommand::ThreadModelSelectionSet(_)) {
                detach.apply_model_selection =
                    apply_model_selection(services, cx, command, selection).await?;
            }
            plan.releases
        }
        _ => Vec::new(),
    };
    detach.live = sessions
        .iter()
        .filter(|session| ids.contains(&session.id) && model::is_live(session))
        .cloned()
        .collect();

    let ends_thread = matches!(
        client,
        ClientCommand::ThreadArchive(_) | ClientCommand::ThreadSettle(_)
    );
    if !ends_thread && !detach.live.is_empty() {
        let change = match client {
            ClientCommand::ThreadRuntimeModeSet(_) => Some("change the runtime mode"),
            ClientCommand::ThreadMetadataUpdate(update)
                if update.expected_worktree_path.is_none()
                    && value(&update.continuation).is_none() =>
            {
                Some("switch worktrees")
            }
            _ => None,
        };
        if let Some(change) = change {
            let runs = cx
                .records(id, &[RecordField::Runs], Default::default())
                .await?;
            let runtime_mode = matches!(client, ClientCommand::ThreadRuntimeModeSet(_));
            let blocked = runs.runs.iter().any(|run| {
                matches!(run.status, RunStatus::Starting | RunStatus::Running)
                    && (!runtime_mode
                        || detach.live.iter().any(|session| {
                            session.provider_instance_id == run.provider_instance_id
                        }))
            });
            if blocked {
                return Err(refuse(
                    cx,
                    command,
                    format!("Thread {id} has an active turn. Stop the current turn to {change}."),
                ));
            }
        }
        refuse_background_work(
            services,
            cx,
            command,
            &detach.live,
            &records.provider_threads,
        )
        .await?;
    }
    Ok(detach)
}

/// A rewind works on the thread's provider thread (`ensureProviderCanChange`).
async fn refuse_during_rewind(cx: &Decide<'_>, command: &Command) -> Result<(), DispatchError> {
    let thread = load_thread(cx, command.thread_id()).await?;
    let Some(rollback) = value(&thread.rollback_request_id) else {
        return Ok(());
    };
    let rewinding = cx.reads.command_has_unsettled_effects(rollback).await;
    if rewinding.map_err(|error| cx.fail(command, talia_kernel::cause(error)))? {
        let why = "Wait for the thread to finish rewinding before changing providers.";
        return Err(refuse(cx, command, why));
    }
    Ok(())
}

pub(crate) async fn refuse_background_work(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    live: &[ProviderSession],
    provider_threads: &[ProviderThread],
) -> Result<(), DispatchError> {
    let Some(sessions) = services.sessions.get() else {
        return Ok(());
    };
    for session in live {
        let Some(runtime) = sessions.get(&session.id).await else {
            continue;
        };
        let pooled = session
            .capabilities
            .sessions
            .supports_multiple_provider_threads_per_session;
        let busy = if pooled {
            let mut busy = false;
            for provider_thread in provider_threads {
                if provider_thread.provider_session_id.as_ref() == Some(&session.id) {
                    busy |= runtime.has_background_work(Some(provider_thread)).await;
                }
            }
            busy
        } else {
            runtime.has_background_work(None).await
        };
        if busy {
            return Err(refuse(
                cx,
                command,
                "The current session is still running background agents or commands, and this change would end them. Wait for them to finish, or press Stop, then try again.",
            ));
        }
    }
    Ok(())
}

/// A model change that keeps the session is handed to the running turn.
async fn apply_model_selection(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    selection: &talia_model::ModelSelection,
) -> Result<Option<EffectRequest>, DispatchError> {
    let records = cx
        .records(
            command.thread_id(),
            &[
                RecordField::Runs,
                RecordField::ProviderThreads,
                RecordField::ProviderTurns,
            ],
            Default::default(),
        )
        .await?;
    let Some(run) = records
        .runs
        .iter()
        .filter(|run| run.status == RunStatus::Running)
        .min_by_key(|run| run.ordinal)
    else {
        return Ok(None);
    };
    let Some(provider_thread) = records
        .provider_threads
        .iter()
        .find(|thread| Some(&thread.id) == run.provider_thread_id.as_ref())
    else {
        return Ok(None);
    };
    let running = records.provider_turns.iter().any(|turn| {
        turn.provider_thread_id == provider_thread.id
            && turn.run_attempt_id == run.active_attempt_id
            && Some(&turn.node_id) == run.root_node_id.as_ref()
            && turn.status == talia_contracts::OrchestrationV2ProviderTurnStatus::Running
    });
    let Some(session_id) = provider_thread
        .provider_session_id
        .as_ref()
        .filter(|_| running)
    else {
        return Ok(None);
    };
    let Some(sessions) = services.sessions.get() else {
        return Ok(None);
    };
    let applies = sessions
        .get(session_id)
        .await
        .is_some_and(|runtime| runtime.features().apply_model_selection);
    Ok(applies.then(|| EffectRequest::ApplyModelSelection {
        provider_session_id: session_id.clone(),
        provider_thread_id: provider_thread.id.clone(),
        model_selection: selection.clone(),
    }))
}

pub(crate) fn detach_session(
    cx: &mut Decide<'_>,
    command: &Command,
    session: &ProviderSession,
    reason: &str,
    revoke_mcp_credential: bool,
    now: Timestamp,
) {
    let driver: ProviderDriverKind = session.driver.clone();
    let mut draft = EventDraft::new(
        command.thread_id().clone(),
        now,
        EventBody::ProviderSessionDetached(Box::new(ProviderSessionDetached {
            provider_session_id: session.id.clone(),
            detached_at: now,
            reason: Some(Some(reason.to_owned())),
        })),
    )
    .instance(session.provider_instance_id.clone());
    draft.driver = Some(driver);
    cx.emit(draft);
    cx.effect(
        command,
        &format!("provider-session.detach:{}", session.id),
        EffectRequest::SessionDetach {
            provider_session_id: session.id.clone(),
            detail: Some(reason.to_owned()),
            revoke_mcp_credential: revoke_mcp_credential.then_some(true),
            handoff_provider_thread: None,
            handoff_run_id: None,
        },
    );
}
