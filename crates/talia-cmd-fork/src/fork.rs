//! `thread.fork`: a new thread that goes on from one of another thread's turns
//! (`Orchestrator.ts:7237-7403`, `ThreadForkService.ts`). It gets no run and no
//! agent yet, only a transfer that waits for its first message.

use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2AppThreadForkedFromRun as ForkedFromRun,
    OrchestrationV2AppThreadLineage as Lineage,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CommandThreadFork as ThreadFork,
    OrchestrationV2ContextSourcePoint as ContextSourcePoint,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2NativeRefStrength as RefStrength,
    OrchestrationV2ThreadForkSourcePoint as SourcePoint, ThreadGroup, TrimmedNonEmptyString,
};
use talia_kernel::{Decide, DispatchError, RecordFilter, cause};
use talia_model::*;
use talia_prims::ids;
use talia_rules as rules;

use crate::Services;
use crate::helpers::{projection, refuse, refuse_above_limit, value};

pub(crate) async fn fork(
    services: &Services,
    cx: &mut Decide<'_>,
    command: &Command,
    fork: &ThreadFork,
) -> Result<(), DispatchError> {
    let source_id = &fork.source_thread_id;
    let side_chat = value(&fork.side_chat) == Some(&true);
    let mut fields = vec![RecordField::Runs];
    if matches!(fork.source_point, SourcePoint::Checkpoint(_)) {
        fields.push(RecordField::Checkpoints);
    }
    fields.extend([
        RecordField::ProviderThreads,
        RecordField::ProviderTurns,
        RecordField::Attempts,
    ]);
    let records = { cx.reads }
        .thread_records(source_id, &fields, RecordFilter::default())
        .await;
    let source = records.map_err(|error| projection(source_id, error))?;
    refuse_above_limit(cx, command, &source.thread)?;
    let point = &fork.source_point;
    let run = rules::run_for_source_point(&source.runs, &source.checkpoints, point);

    let deleted = source.thread.deleted_at.is_some();
    // A fork that is still there shows the turns of its deleted source.
    let shown = match run {
        Some(run) if deleted && !side_chat => {
            let shown = cx.reads.is_run_shown_by_live_fork(source_id, &run.id).await;
            shown.map_err(|error| projection(source_id, error))?
        }
        _ => false,
    };
    if deleted && !shown {
        let why = format!("Thread {source_id} was deleted.");
        return Err(refuse(cx, command, why));
    }
    let worktree = source.thread.worktree_path.as_ref();
    let worktree = worktree.map(|path| path.as_str());
    let held = services.holds.get();
    let held = held.is_some_and(|holds| holds.is_held(source_id));
    if side_chat && (rules::worktree_pending(worktree, &source.runs) || held) {
        let status = match worktree {
            None => "has no worktree yet",
            Some(_) => "is still preparing its worktree",
        };
        return Err(refuse(
            cx,
            command,
            format!(
                "Thread {source_id} {status}. Start the side chat once its worktree is set up."
            ),
        ));
    }
    let target = cx.reads.find_thread(&fork.target_thread_id).await;
    if target
        .map_err(|error| projection(&fork.target_thread_id, error))?
        .is_some()
    {
        return Err(DispatchError::ThreadExists {
            command_id: fork.command_id.clone(),
            thread_id: fork.target_thread_id.clone(),
        });
    }
    // A side chat may open during the first turn of its parent; it is told what
    // happened so far instead.
    let opens_early = side_chat && matches!(point, SourcePoint::LatestStable(_));
    if run.is_none() && !opens_early {
        let why = format!(
            "No stable source run was found for fork source {}.",
            point_kind(point)
        );
        return Err(refuse(cx, command, why));
    }
    if let Some(run) = run.filter(|run| !is_forkable(run.status)) {
        let why = format!(
            "Fork source run {} is {}; in-progress and rolled-back runs cannot be forked.",
            run.id,
            run.status.as_str()
        );
        return Err(refuse(cx, command, why));
    }

    let now = value(&fork.created_at).copied();
    let now = now.unwrap_or_else(|| cx.now());
    let transfer_id = ids::context_transfer(
        "fork",
        source_id.as_str(),
        fork.target_thread_id.as_str(),
        &cx.env.uuids.v4(),
    );
    let transfer_id = ContextTransferId::new(transfer_id).expect("the id has a prefix");
    let settings = services.settings.get();
    let groups = !side_chat
        && !deleted
        && rules::can_share_group(&source.thread)
        && settings.is_some_and(|settings| settings.current().thread_groups_enabled);
    let group = value(&source.thread.group).cloned();
    let made_group = match groups && group.is_none() {
        true => rules::new_group_for(&source.thread, &cx.env.uuids.v4()),
        false => None,
    };
    let group = group.or_else(|| made_group.clone()).filter(|_| groups);
    let lineage = &source.thread.lineage;
    if side_chat {
        let nested = value(&lineage.side_chat) == Some(&true);
        let task = lineage.relationship_to_parent == Some(Relationship::Subagent)
            || value(&source.thread.delegated_from).is_some();
        if nested || task {
            let why = match nested {
                true => "A side chat cannot start another side chat.",
                false => "A subagent cannot start a side chat.",
            };
            return Err(cx.fail(command, cause(PlanError(why))));
        }
    }
    let thread = target_thread(&source.thread, run, fork, group, now);
    let transfer = transfer(&source, run, fork, transfer_id, now);

    let instance = thread.provider_instance_id.clone();
    let from = transfer.source_provider_instance_id.clone();
    let emit = |cx: &mut Decide<'_>, thread_id: &ThreadId, instance, body| {
        cx.emit(EventDraft::new(thread_id.clone(), now, body).instance(instance));
    };
    let target_id = &fork.target_thread_id;
    let created = EventBody::ThreadCreated(Box::new(thread));
    emit(cx, target_id, instance.clone(), created);
    if let Some(group) = made_group {
        let mut grouped = source.thread.clone();
        grouped.group = Some(Some(group));
        let instance = grouped.provider_instance_id.clone();
        let body = EventBody::ThreadTagsUpdated(Box::new(grouped));
        emit(cx, source_id, instance, body);
    }
    let body = EventBody::ContextTransferCreated(Box::new(transfer));
    emit(cx, target_id, from.unwrap_or(instance), body);
    Ok(())
}

/// `ThreadForkPlanError`.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct PlanError(&'static str);

pub(crate) fn point_kind(point: &SourcePoint) -> &'static str {
    match point {
        SourcePoint::LatestStable(_) => "latest_stable",
        SourcePoint::Run(_) => "run",
        SourcePoint::Checkpoint(_) => "checkpoint",
    }
}

/// `isForkableSourceRunStatus`: the agent is done with it, whatever came of it.
fn is_forkable(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed
            | RunStatus::Waiting
            | RunStatus::Failed
            | RunStatus::Interrupted
            | RunStatus::Cancelled
    )
}

/// What a fork takes from its source, and what starts anew.
fn target_thread(
    source: &Thread,
    run: Option<&Run>,
    fork: &ThreadFork,
    group: Option<ThreadGroup>,
    now: Timestamp,
) -> Thread {
    let side_chat = value(&fork.side_chat) == Some(&true);
    let title = value(&fork.title).cloned();
    let title = title.unwrap_or_else(|| {
        let title = format!("{} fork", source.title);
        TrimmedNonEmptyString::new(title).expect("a title is not blank")
    });
    let context = match value(&source.lineage.side_chat) {
        _ if side_chat => None,
        Some(true) => source.lineage.parent_thread_id.clone(),
        _ => value(&source.lineage.side_chat_context_thread_id).cloned(),
    };
    let pull_requests = value(&source.pull_requests).map(|links| {
        let links = links.iter().cloned().map(|mut link| {
            link.watch = None;
            link.ended_watch = None;
            link.review_target = None;
            link
        });
        Some(links.collect())
    });
    let forked_from = run.map(|run| {
        ForkedFrom::Run(ForkedFromRun {
            r#type: Default::default(),
            thread_id: source.id.clone(),
            run_id: run.id.clone(),
        })
    });
    Thread {
        delegated_from: None,
        workflow_run: None,
        handoff: None,
        moved_subagent_branches: None,
        rollback_request_id: None,
        group: group.map(Some),
        pull_requests,
        created_by: fork.created_by,
        creation_source: fork.creation_source,
        id: fork.target_thread_id.clone(),
        title,
        title_regeneration: Some(None),
        last_title_regeneration: Some(None),
        title_renamed: Some(Some(false)),
        active_provider_thread_id: None,
        lineage: Lineage {
            parent_thread_id: Some(source.id.clone()),
            relationship_to_parent: Some(Relationship::Fork),
            root_thread_id: source.lineage.root_thread_id.clone(),
            side_chat: side_chat.then_some(Some(true)),
            side_chat_context_thread_id: context.map(Some),
            workflow_step: None,
        },
        forked_from,
        created_at: now,
        updated_at: now,
        archived_at: None,
        settled_override: None,
        settled_at: None,
        unsettled_at: Some(None),
        snoozed_until: Some(None),
        snoozed_at: Some(None),
        last_snooze_wake_at: Some(None),
        limit_recovery: Some(None),
        rollback_failure: Some(None),
        rollback_unrestored: Some(None),
        pinned_at: Some(None),
        pin_order_key: Some(None),
        active_order_key: Some(None),
        active_order_at: Some(None),
        auto_settle_disabled_at: Some(None),
        guest_share: Some(None),
        last_visited_at: None,
        opens: Some(None),
        deleted_at: None,
        ..source.clone()
    }
}

fn transfer(
    source: &ThreadRecords,
    run: Option<&Run>,
    fork: &ThreadFork,
    id: ContextTransferId,
    now: Timestamp,
) -> ContextTransfer {
    let provider_thread =
        run.and_then(|run| rules::provider_thread_for_run(&source.provider_threads, run));
    let strong = { provider_thread.and_then(|thread| thread.native_thread_ref.as_ref()) }
        .is_some_and(|native| native.strength == RefStrength::Strong);
    let answered =
        run.filter(|run| strong && matches!(run.status, RunStatus::Completed | RunStatus::Waiting));
    let usage = { answered.and_then(|run| rules::provider_turn_for_run(source, run)) }
        .and_then(|turn| value(&turn.token_usage).cloned());
    ContextTransfer {
        id,
        r#type: TransferType::Fork,
        source_thread_id: source.thread.id.clone(),
        target_thread_id: fork.target_thread_id.clone(),
        source_point: match run {
            Some(run) => rules::context_source_point_for_run(source, run),
            None => ContextSourcePoint {
                thread_id: source.thread.id.clone(),
                run_id: None,
                checkpoint_id: None,
                turn_item_id: None,
                provider_thread_ref: None,
                provider_turn_ref: None,
            },
        },
        base_point: None,
        source_provider_instance_id: Some(match run {
            Some(run) => run.provider_instance_id.clone(),
            None => source.thread.provider_instance_id.clone(),
        }),
        // Only a native fork keeps this context.
        source_token_usage: usage.map(Some),
        target_provider_instance_id: None,
        target_run_id: None,
        status: TransferStatus::Pending,
        resolution: None,
        created_by: fork.created_by,
        error: (!strong).then(|| {
            "Source provider thread does not expose a strong native thread ref.".to_owned()
        }),
        created_at: now,
        updated_at: now,
        consumed_at: None,
    }
}
