//! The first run of a forked thread, and the first after a merge back: how the
//! agent gets the other thread's conversation (`Orchestrator.ts:10464-10770,
//! 10918-11025`; `ContextHandoffService.ts:215-330`).

use std::collections::HashSet;
use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2ContextHandoffStrategy as Strategy,
    OrchestrationV2NativeRefStrength as RefStrength,
    OrchestrationV2ThreadHistoryOrigin as HistoryOrigin,
};
use talia_kernel::{
    Env, ForkHandoffs, ForkHistory, ForkPlan, ForkStart, ForkWay, HandoffError, ItemTail,
    MergeHandoff, MergeHistory, ReadError, Reads, RecordFilter, cause,
};
use talia_model::*;
use talia_prims::js;
use talia_rules::handoff::{self, Route};
use talia_rules::{self as rules, ForkExecution, ForkSource, HandoffStrategy, TurnItemFields};

use crate::helpers::value;
use crate::history;

fn refused(why: String) -> HandoffError {
    HandoffError::Refused(cause(why))
}

fn is_side_chat(thread: &Thread) -> bool {
    value(&thread.lineage.side_chat) == Some(&true)
}

/// The source's runs that came after the fork point; all of them without one.
fn runs_after<'a>(
    source: &'a ThreadRecords,
    run: Option<&'a Run>,
) -> impl Iterator<Item = &'a Run> {
    let runs = source.runs.iter();
    runs.filter(move |later| run.is_none_or(|run| later.ordinal > run.ordinal))
}

pub(crate) async fn plan(
    reads: &Arc<dyn Reads>,
    input: ForkStart<'_>,
) -> Result<ForkPlan, HandoffError> {
    let transfer = input.transfer;
    let fields = [
        RecordField::Runs,
        RecordField::Attempts,
        RecordField::ProviderThreads,
        RecordField::ProviderTurns,
        RecordField::ProviderSessions,
    ];
    let source_id = &transfer.source_thread_id;
    let source = reads.thread_records(source_id, &fields, RecordFilter::default());
    let source = source.await?;
    let run_id = value(&transfer.source_point.run_id);
    let run = run_id.and_then(|id| source.runs.iter().find(|run| run.id == *id));
    let provider_thread =
        run.and_then(|run| rules::provider_thread_for_run(&source.provider_threads, run));
    let has_no_source = is_side_chat(input.thread) && run_id.is_none();
    if !has_no_source && provider_thread.is_none() {
        return Err(refused(format!(
            "Pending fork transfer {} has no resolvable source provider thread.",
            transfer.id
        )));
    }
    if transfer.source_provider_instance_id.is_none() {
        return Err(refused(format!(
            "Pending fork transfer {} has no source provider.",
            transfer.id
        )));
    }
    let (Some(run), Some(provider_thread)) = (run, provider_thread) else {
        return Ok(ForkPlan {
            way: ForkWay::Digest,
            source,
            run: None,
            provider_thread: None,
            provider_turn_id: None,
        });
    };
    let attempt = run.active_attempt_id.as_ref();
    let turn_id = attempt.and_then(|id| {
        let latest = rules::latest_provider_turn_for_attempt(&source.provider_turns, Some(id));
        latest.map(|turn| turn.id.clone()).or_else(|| {
            let mut attempts = source.attempts.iter();
            attempts
                .find(|attempt| attempt.id == *id)?
                .provider_turn_id
                .clone()
        })
    });
    let way = execution(&input, &source, run, provider_thread, turn_id.as_ref())?;
    Ok(ForkPlan {
        way: match way {
            ForkExecution::NativeFork => ForkWay::Native,
            ForkExecution::PortableContext => ForkWay::Told,
        },
        run: Some(run.clone()),
        provider_thread: Some(provider_thread.clone()),
        provider_turn_id: turn_id,
        source,
    })
}

fn execution(
    input: &ForkStart<'_>,
    source: &ThreadRecords,
    run: &Run,
    provider_thread: &ProviderThread,
    turn_id: Option<&ProviderTurnId>,
) -> Result<ForkExecution, HandoffError> {
    let instance = &input.selection.instance_id;
    let mut turns = source.provider_turns.iter();
    let turn = turns.find(|turn| Some(&turn.id) == turn_id);
    let rolled_back: HashSet<&RunId> = runs_after(source, Some(run))
        .filter(|run| run.status == RunStatus::RolledBack)
        .map(|run| &run.id)
        .collect();
    let taken_back = |turn: &ProviderTurn| {
        source.attempts.iter().any(|attempt| {
            Some(&attempt.id) == turn.run_attempt_id.as_ref()
                && rolled_back.contains(&attempt.run_id)
        })
    };
    // From the newest turn the head of the session is copied, which every agent
    // that copies sessions can do.
    let from_specific_turn = match turn {
        None => runs_after(source, Some(run)).next().is_some(),
        Some(turn) => source.provider_turns.iter().any(|later| {
            later.provider_thread_id == turn.provider_thread_id
                && later.ordinal > turn.ordinal
                && !taken_back(later)
        }),
    };
    // Some agents say what they can do only once a session is open.
    let session = source.provider_sessions.iter().find(|session| {
        Some(&session.id) == provider_thread.provider_session_id.as_ref()
            && session.provider_instance_id == *instance
    });
    let capabilities = session.map_or(input.capabilities, |session| &session.capabilities);
    // An agent that cannot drop turns was given an empty session by a rewind.
    let lost_history = !capabilities
        .checkpointing
        .provider_can_rollback_conversation
        && !rolled_back.is_empty();
    let native = provider_thread.native_thread_ref.as_ref();
    let check = rules::CapabilityCheck {
        command_id: input.command_id,
        thread_id: &input.thread.id,
        provider_instance_id: instance,
        capabilities,
    };
    let decided = check.decide_fork_execution(ForkSource {
        same_provider: input.transfer.source_provider_instance_id.as_ref() == Some(instance),
        has_strong_native_source: !lost_history
            && native.is_some_and(|native| native.strength == RefStrength::Strong),
        has_native_turn_boundary: turn.is_some_and(|turn| turn.native_turn_ref.is_some()),
        source_run_status: run.status,
        from_specific_turn,
        source_busy: runs_after(source, Some(run)).any(rules::is_active_run),
    });
    decided.map_err(|error| HandoffError::Refused(cause(error)))
}

/// What a fork from `run` takes along: what its source inherited, then the
/// source's own (`readForkHistoryItems`).
pub(crate) async fn fork_items(
    reads: &Arc<dyn Reads>,
    source: &ThreadRecords,
    run: &Run,
    fork: &ThreadId,
) -> Result<Vec<TurnItem>, ReadError> {
    let own = history::own_history(reads, source, run.ordinal, fork).await?;
    if own.cleared {
        return Ok(own.items);
    }
    let mut items = history::inherited(reads, &source.thread).await?;
    items.extend(own.items);
    Ok(items)
}

pub(crate) async fn fork_history(
    reads: &Arc<dyn Reads>,
    env: &Env,
    input: ForkHistory<'_>,
) -> Result<ForkHandoffs, HandoffError> {
    let ForkHistory {
        run,
        thread,
        transfer,
        plan,
    } = input;
    let side_chat = is_side_chat(thread);
    let mut found = ForkHandoffs::default();
    let route = |from: &ProviderInstanceId, threads, covered| Route {
        id: history::handoff_id(env, &thread.id, from.as_str(), &run.selection.instance_id),
        transfer_id: Some(transfer.id.clone()),
        thread_id: thread.id.clone(),
        target_run_id: run.run_id.clone(),
        from: threads,
        to: run.provider_thread_id.clone(),
        covered,
        now: run.now,
    };
    let source = &plan.source;
    if plan.way == ForkWay::Told
        && let (Some(source_run), Some(from)) = (&plan.run, &plan.provider_thread)
    {
        let items = fork_items(reads, source, source_run, &thread.id).await?;
        let covered = handoff::covered_ordinals(&source.runs, items.iter().map(|i| i.run_id()));
        let route = route(
            &source_run.provider_instance_id,
            vec![from.id.clone()],
            covered,
        );
        // A side chat does not show its parent's history.
        let shown_in = if side_chat {
            &source.thread.id
        } else {
            &thread.id
        };
        let strategy = Strategy::FullThreadSummary;
        let items: Vec<&TurnItem> = items.iter().collect();
        let told = handoff::provider_handoff(route, shown_in, strategy, &items, &source.runs);
        found.told = Some(told);
    }
    if side_chat {
        let (lines, covered) = digest(reads, plan).await?;
        let from = transfer.source_provider_instance_id.as_ref();
        let from = from.unwrap_or(&run.selection.instance_id);
        let route = route(from, Vec::new(), covered);
        found.side_chat = Some(handoff::side_chat(route, &source.thread.id, &lines));
    }
    Ok(found)
}

/// What the parent did beside a side chat, a line for each item, oldest first,
/// and the runs that covers. Without a fork point that is its whole history.
async fn digest(
    reads: &Arc<dyn Reads>,
    plan: &ForkPlan,
) -> Result<(Vec<String>, handoff::CoveredRuns), ReadError> {
    let source = &plan.source;
    let mut run_ids: Vec<Option<RunId>> = runs_after(source, plan.run.as_ref())
        // The parent's agent has not seen what is queued.
        .filter(|run| !matches!(run.status, RunStatus::Queued | RunStatus::RolledBack))
        .map(|run| Some(run.id.clone()))
        .collect();
    let mut inherited = Vec::new();
    if plan.run.is_none() {
        if source.thread.history_origin == Some(Some(HistoryOrigin::V1Import)) {
            run_ids.push(None);
        }
        inherited = history::inherited(reads, &source.thread).await?;
    }
    let newest_first = newest_lines(reads, source, run_ids).await?;
    let covered = handoff::covered_ordinals(
        &source.runs,
        { inherited.iter().map(|item| item.run_id()) }
            .chain(newest_first.iter().map(|(run_id, _)| run_id.as_ref())),
    );
    let lines = inherited.iter().filter_map(handoff::digest_line);
    let own = newest_first.into_iter().rev().map(|(_, line)| line);
    Ok((lines.chain(own).collect(), covered))
}

/// `readSideChatDigest`: reads no more than fits.
async fn newest_lines(
    reads: &Arc<dyn Reads>,
    source: &ThreadRecords,
    run_ids: Vec<Option<RunId>>,
) -> Result<Vec<(Option<RunId>, String)>, ReadError> {
    const PAGE: u64 = 32;
    let mut lines = Vec::new();
    let mut size = 0;
    let mut before = None;
    loop {
        let tail = ItemTail {
            run_ids: run_ids.clone(),
            types: handoff::DIGEST_TYPES.to_vec(),
            limit: PAGE,
            before,
        };
        let page = reads.turn_item_tail(&source.thread.id, tail).await?;
        let last = (page.len() as u64 >= PAGE).then(|| page.last()).flatten();
        before = last.map(|item| (item.ordinal(), item.id().clone()));
        for item in handoff::visible_items(&source.runs, &source.attempts, page) {
            let Some(line) = handoff::digest_line(&item) else {
                continue;
            };
            size += js::utf16_len(&line) + 1;
            lines.push((item.run_id().cloned(), line));
            // The line that does not fit stays, so the text says that some are
            // left out.
            if size >= handoff::SIDE_CHAT_CONTEXT_MAX {
                return Ok(lines);
            }
        }
        if before.is_none() {
            return Ok(lines);
        }
    }
}

pub(crate) async fn merge_history(
    reads: &Arc<dyn Reads>,
    env: &Env,
    input: MergeHistory<'_>,
) -> Result<MergeHandoff, HandoffError> {
    let MergeHistory { run, transfer } = input;
    let fields = [
        RecordField::Runs,
        RecordField::Attempts,
        RecordField::ProviderThreads,
        RecordField::ProviderTurns,
    ];
    let source_id = &transfer.source_thread_id;
    let source = reads.thread_records(source_id, &fields, RecordFilter::default());
    let source = source.await?;
    let run_id = value(&transfer.source_point.run_id);
    let source_run = { source.runs.iter() }.find(|run| Some(&run.id) == run_id);
    let missing = |what: &str| {
        refused(format!(
            "Pending merge-back transfer {} has no resolvable source {what}.",
            transfer.id
        ))
    };
    let source_run = source_run.ok_or_else(|| missing("run"))?;
    let from = rules::provider_thread_for_run(&source.provider_threads, source_run);
    let from = from.ok_or_else(|| missing("provider thread"))?;
    let target = &transfer.target_thread_id;
    history::ensure_told(&run, target, HandoffStrategy::ForkDeltaContext)?;

    let mut kept = ThreadRecords::of(source.thread.clone());
    kept.runs = { source.runs.iter() }
        .filter(|run| run.ordinal <= source_run.ordinal)
        .cloned()
        .collect();
    let run_ids = kept.runs.iter().map(|run| Some(run.id.clone())).collect();
    kept.turn_items = history::items_of(reads, source_id, Some(run_ids)).await?;
    let (_, items) = rules::turn_items_since_context_boundary(&kept);
    let items = items.into_iter().cloned().collect();
    let items = handoff::visible_items(&source.runs, &source.attempts, items);
    let instance = &run.selection.instance_id;
    let route = Route {
        id: history::handoff_id(
            env,
            target,
            source_run.provider_instance_id.as_str(),
            instance,
        ),
        transfer_id: Some(transfer.id.clone()),
        thread_id: target.clone(),
        target_run_id: run.run_id.clone(),
        from: vec![from.id.clone()],
        to: run.provider_thread_id.clone(),
        covered: handoff::covered_ordinals(&source.runs, items.iter().map(|i| i.run_id())),
        now: run.now,
    };
    let items: Vec<&TurnItem> = items.iter().collect();
    Ok(MergeHandoff {
        handoff: handoff::fork_delta(route, source_id, &items),
        source_run: source_run.clone(),
    })
}
