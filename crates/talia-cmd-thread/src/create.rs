//! `thread.create` (`Orchestrator.ts:4880-5011`), with its first message
//! (`Orchestrator.ts:18651-18662`).

use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2AppThreadLineage as Lineage, OrchestrationV2CommandThreadCreate as ThreadCreate,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus, ThreadPullRequestLink, stored,
};
use talia_kernel::{Decide, DispatchError, cause};
use talia_model::{
    ClientCommand, Command, EventBody, EventDraft, ProviderThread, Thread, Timestamp, derive,
};

use crate::Services;
use crate::helpers::{find_thread, value};

pub(crate) async fn create(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    create: &ThreadCreate,
) -> Result<(), DispatchError> {
    // Deleted threads reserve their ids too; recreating one would overwrite its history.
    if find_thread(cx, &create.thread_id).await?.is_some() {
        return Err(DispatchError::ThreadExists {
            command_id: create.command_id.clone(),
            thread_id: create.thread_id.clone(),
        });
    }
    let now = cx.now();
    // Clients hide groups while the setting is off. A thread one still asks to
    // group starts ungrouped.
    let groups_enabled = services
        .settings
        .get()
        .is_some_and(|settings| settings.current().thread_groups_enabled);
    let group = value(&create.group)
        .filter(|_| groups_enabled)
        .map(|group| Some(group.clone()));
    let pull_requests = match value(&create.review_pull_request) {
        None => Vec::new(),
        Some(request) => vec![review_link(cx, command, request, now)?],
    };
    // Only stamped work names a remote parent, so a client cannot claim one.
    let link_origin = value(&create.link_origin);
    let thread = Thread {
        created_by: create.created_by.clone(),
        creation_source: create.creation_source.clone(),
        id: create.thread_id.clone(),
        project_id: create.project_id.clone(),
        title: create.title.clone(),
        title_renamed: (create.title_renamed == Some(Some(true))).then_some(Some(true)),
        provider_instance_id: create.model_selection.instance_id.clone(),
        model_selection: create.model_selection.clone(),
        runtime_mode: create.runtime_mode.clone(),
        interaction_mode: create.interaction_mode.clone(),
        branch: create.branch.clone(),
        worktree_path: create
            .worktree_path
            .as_ref()
            .map(|path| path.as_str().try_into())
            .transpose()
            .map_err(|error| cx.fail(command, cause(format!("{error}"))))?,
        tool_overrides: create.tool_overrides.clone().filter(Option::is_some),
        group,
        active_provider_thread_id: None,
        pull_requests: Some(Some(pull_requests)),
        link_origin: link_origin.map(|origin| Some(origin.clone())),
        delegated_from: link_origin
            .and(value(&create.delegated_from))
            .map(|from| Some(from.clone())),
        workflow_run: value(&create.workflow_run).map(|run| Some(run.clone())),
        lineage: Lineage {
            parent_thread_id: None,
            relationship_to_parent: None,
            root_thread_id: create.thread_id.clone(),
            side_chat: None,
            side_chat_context_thread_id: None,
            workflow_step: value(&create.workflow_run).map(|_| Some(true)),
        },
        forked_from: None,
        created_at: now,
        updated_at: now,
        archived_at: None,
        settled_override: None,
        settled_at: None,
        snoozed_until: Some(None),
        snoozed_at: Some(None),
        last_visited_at: None,
        deleted_at: None,
        linked_pull_request: None,
        branch_pull_request: None,
        issues: None,
        history_origin: None,
        handoff: None,
        moved_subagent_branches: None,
        unsettled_at: None,
        last_snooze_wake_at: None,
        limit_recovery: None,
        guest_share: None,
        pinned_at: None,
        auto_settle_disabled_at: None,
        pin_order_key: None,
        active_order_key: None,
        active_order_at: None,
        tags: None,
        opens: None,
        title_regeneration: None,
        last_title_regeneration: None,
        rollback_request_id: None,
        rollback_failure: None,
        rollback_unrestored: None,
    };
    cx.emit(
        EventDraft::new(
            create.thread_id.clone(),
            now,
            EventBody::ThreadCreated(Box::new(thread)),
        )
        .instance(create.model_selection.instance_id.clone()),
    );
    import_native_thread(cx, command, create, now).await?;
    if let Some(message) = initial_message(create) {
        let message = message.map_err(|error| cx.fail(command, cause(error)))?;
        cx.nested(&Command::from(message)).await?;
    }
    Ok(())
}

/// The link a review thread starts with.
fn review_link(
    cx: &Decide<'_>,
    command: &Command,
    request: &talia_contracts::OrchestrationV2CommandThreadCreateReviewPullRequest,
    now: Timestamp,
) -> Result<ThreadPullRequestLink, DispatchError> {
    let linked_at = serde_json::to_value(now);
    let link = stored::to_value(request).and_then(|mut link| {
        if let Value::Object(fields) = &mut link {
            fields.insert("source".into(), json!("agent"));
            fields.insert("reviewTarget".into(), json!(true));
            fields.insert("linkedAt".into(), linked_at?);
            fields.insert("snapshot".into(), Value::Null);
            fields.insert("stack".into(), Value::Null);
        }
        serde_json::from_value(link)
    });
    link.map_err(|error| cx.fail(command, cause(error)))
}

/// A thread that continues a conversation the agent already holds.
async fn import_native_thread(
    cx: &mut Decide<'_>,
    command: &Command,
    create: &ThreadCreate,
    now: Timestamp,
) -> Result<(), DispatchError> {
    let Some(imported) = value(&create.imported_native_thread) else {
        return Ok(());
    };
    let instance = &create.model_selection.instance_id;
    let driver = &imported.r#ref.driver;
    let id = derive::provider_thread(driver, Some(instance), &imported.r#ref.native_id);
    // Deleted threads retain provider records referenced by their runs.
    let retained = cx.reads.has_provider_thread(&create.thread_id, &id).await;
    let retained = retained.map_err(|error| DispatchError::Projection {
        thread_id: create.thread_id.clone(),
        cause: Some(cause(error)),
    })?;
    let id = if retained {
        derive::reimported_provider_thread(&id, &create.thread_id)
    } else {
        id
    };
    let native_ref = stored::to_value(&imported.r#ref)
        .and_then(serde_json::from_value)
        .map_err(|error| cx.fail(command, cause(error)))?;
    let provider_thread = ProviderThread {
        id,
        driver: driver.clone(),
        provider_instance_id: instance.clone(),
        provider_session_id: None,
        app_thread_id: Some(create.thread_id.clone()),
        owner_node_id: None,
        native_thread_ref: Some(native_ref),
        native_conversation_head_ref: None,
        status: ProviderThreadStatus::NotLoaded,
        first_run_ordinal: None,
        last_run_ordinal: None,
        handoff_ids: Vec::new(),
        forked_from: None,
        pending_background_tasks: None,
        context_usage: Some(None),
        native_metadata: Some(value(&imported.metadata).cloned()),
        goal: None,
        created_at: now,
        updated_at: now,
    };
    let mut draft = EventDraft::new(
        create.thread_id.clone(),
        now,
        EventBody::ProviderThreadUpdated(Box::new(provider_thread)),
    )
    .instance(instance.clone());
    draft.driver = Some(driver.clone());
    cx.emit(draft);
    Ok(())
}

/// `threadCreateInitialMessage`: the first message as the `message.dispatch`
/// command it stands for.
fn initial_message(create: &ThreadCreate) -> Option<Result<ClientCommand, serde_json::Error>> {
    let message = value(&create.initial_message)?;
    Some(stored::to_value(message).and_then(|mut message| {
        let selection = stored::to_value(&create.model_selection)?;
        let created_by = serde_json::to_value(&create.created_by)?;
        let creation_source = serde_json::to_value(&create.creation_source)?;
        if let Value::Object(fields) = &mut message {
            let dispatch_mode = match fields.remove("workspaceStrategy") {
                Some(strategy) if !strategy.is_null() => {
                    json!({ "type": "defer_start", "workspaceStrategy": strategy })
                }
                _ => json!({ "type": "start_immediately" }),
            };
            fields.insert("type".into(), json!("message.dispatch"));
            fields.insert("commandId".into(), json!(create.command_id));
            fields.insert("threadId".into(), json!(create.thread_id));
            fields.insert("modelSelection".into(), selection);
            fields.insert("dispatchMode".into(), dispatch_mode);
            fields.insert("createdBy".into(), created_by);
            fields.insert("creationSource".into(), creation_source);
        }
        serde_json::from_value(message)
    }))
}
