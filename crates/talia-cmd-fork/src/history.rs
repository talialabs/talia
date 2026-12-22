//! What the next agent is told: which runs, from which threads, under which
//! ids (`Orchestrator.ts:3330-3520, 10720-10890, 8110-8230`;
//! `ContextHandoffService.ts:150-245`).

use std::collections::HashSet;
use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2ContextHandoffCoveredRunOrdinals as Covered,
    OrchestrationV2ContextHandoffStrategy as Strategy,
    OrchestrationV2ThreadHistoryOrigin as HistoryOrigin,
};
use talia_kernel::{
    Env, HandoffError, HandoffRun, ReadError, Reads, RecordFilter, RestartHistory, SwitchHandoff,
    SwitchHandoffs, SwitchHistory, SwitchStart, cause,
};
use talia_model::*;
use talia_prims::ids;
use talia_rules::handoff::{self, Route, Shown, SwitchTransfer};
use talia_rules::{self as rules, HandoffStrategy, TurnItemFields};

/// The items of some runs of a thread, `None` for those without a run; of the
/// whole thread without `runs`.
pub(crate) async fn items_of(
    reads: &Arc<dyn Reads>,
    thread_id: &ThreadId,
    runs: Option<Vec<Option<RunId>>>,
) -> Result<Vec<TurnItem>, ReadError> {
    let filter = RecordFilter {
        turn_item_run_ids: runs,
        ..Default::default()
    };
    let found = reads.thread_records(thread_id, &[RecordField::TurnItems], filter);
    let mut items = found.await?.turn_items;
    items.sort_by(|a, b| (a.ordinal(), a.id().as_str()).cmp(&(b.ordinal(), b.id().as_str())));
    Ok(items)
}

/// What an imported thread held before it came here.
pub(crate) async fn imported_items(
    reads: &Arc<dyn Reads>,
    thread: &Thread,
    boundary: u64,
) -> Result<Vec<TurnItem>, ReadError> {
    if thread.history_origin != Some(Some(HistoryOrigin::V1Import)) || boundary > 0 {
        return Ok(Vec::new());
    }
    items_of(reads, &thread.id, Some(vec![None])).await
}

pub(crate) fn handoff_id(
    env: &Env,
    thread: &ThreadId,
    from: &str,
    to: &ProviderInstanceId,
) -> ContextHandoffId {
    let id = ids::context_handoff(thread.as_str(), from, to.as_str(), &env.uuids.v4());
    ContextHandoffId::new(id).expect("the id has a prefix")
}

fn transfer_id(env: &Env, thread: &ThreadId) -> ContextTransferId {
    let thread = thread.as_str();
    let id = ids::context_transfer("provider_handoff", thread, thread, &env.uuids.v4());
    ContextTransferId::new(id).expect("the id has a prefix")
}

pub(crate) fn ensure_told(
    run: &HandoffRun<'_>,
    thread_id: &ThreadId,
    strategy: HandoffStrategy,
) -> Result<(), HandoffError> {
    let check = rules::CapabilityCheck {
        command_id: run.command_id,
        thread_id,
        provider_instance_id: &run.selection.instance_id,
        capabilities: run.capabilities,
    };
    let told = check.ensure_context_handoff(strategy);
    told.map_err(|error| HandoffError::Refused(cause(error)))
}

/// `prepareLegacyImport`
pub(crate) fn imported(
    env: &Env,
    run: &HandoffRun<'_>,
    thread_id: &ThreadId,
    items: &[TurnItem],
) -> Option<ContextHandoff> {
    if items.is_empty() {
        return None;
    }
    let route = Route {
        id: handoff_id(env, thread_id, "legacy", &run.selection.instance_id),
        transfer_id: None,
        thread_id: thread_id.clone(),
        target_run_id: run.run_id.clone(),
        from: Vec::new(),
        to: run.provider_thread_id.clone(),
        covered: Covered { from: 1, to: 1 },
        now: run.now,
    };
    let items: Vec<&TurnItem> = items.iter().collect();
    Some(handoff::legacy_import(route, &items))
}

pub(crate) async fn switch(
    reads: &Arc<dyn Reads>,
    env: &Env,
    input: SwitchHistory<'_>,
) -> Result<SwitchHandoffs, HandoffError> {
    let SwitchHistory {
        run,
        records,
        active,
        boundary,
        ..
    } = input;
    let thread = &records.thread;
    let target = &run.selection.instance_id;
    let merging = input.start == SwitchStart::Message { merging: true };
    let full = input.needs_full || merging;
    let runs = &records.runs;
    let completed = runs.iter().any(|run| run.status == RunStatus::Completed);
    let latest = runs.iter().rfind(|run| rules::is_handoff_source_run(run));
    let seen = rules::last_delivered_run_for_provider_thread(records, run.provider_thread_id);
    let after = seen.filter(|_| !merging).map_or(0, |run| run.ordinal);
    let latest = latest.filter(|latest| {
        // The queue takes the target to know what ran on it last.
        input.start != SwitchStart::Queue || latest.provider_instance_id != *target
    });
    let covered: Vec<&Run> = { runs.iter() }
        .filter(|run| {
            rules::is_handoff_source_run(run)
                && run.ordinal >= boundary
                && run.ordinal > after
                && latest.is_some_and(|latest| run.ordinal <= latest.ordinal)
        })
        .collect();
    let leaves = active.is_some_and(|active| active.provider_instance_id != *target);
    let inherits = full
        && boundary == 0
        && (!covered.is_empty() || (leaves && rules::pending_fork_transfer(records).is_none()));
    let mut items = match inherits {
        true => inherited(reads, thread).await?,
        false => Vec::new(),
    };
    let imported_items = imported_items(reads, thread, boundary).await?;

    let has_history = !covered.is_empty() || !items.is_empty();
    let source = latest.filter(|_| !covered.is_empty());
    let from = match source {
        Some(latest) => Some(&latest.provider_instance_id),
        None => active.map(|active| &active.provider_instance_id),
    };
    let from = from.filter(|_| has_history);
    let mut switch = None;
    if let Some(from) = from {
        let strategy = if full {
            HandoffStrategy::FullThreadSummary
        } else {
            HandoffStrategy::DeltaContext
        };
        ensure_told(&run, &thread.id, strategy)?;
        let transfer_id = transfer_id(env, &thread.id);
        if full && completed {
            items.extend(imported_items.iter().cloned());
        }
        if !covered.is_empty() {
            let runs = covered.iter().map(|run| Some(run.id.clone())).collect();
            items.extend(items_of(reads, &thread.id, Some(runs)).await?);
        }
        let mut known = HashSet::new();
        let mut from_threads: Vec<ProviderThreadId> = { covered.iter() }
            .filter_map(|run| run.provider_thread_id.clone())
            .filter(|id| known.insert(id.clone()))
            .collect();
        if covered.is_empty() {
            from_threads.extend(active.map(|active| active.id.clone()));
        }
        let ordinal = |run: Option<&&Run>| run.map_or(1, |run| run.ordinal);
        let route = Route {
            id: handoff_id(env, &thread.id, from.as_str(), target),
            transfer_id: Some(transfer_id),
            thread_id: thread.id.clone(),
            target_run_id: run.run_id.clone(),
            from: from_threads,
            to: run.provider_thread_id.clone(),
            covered: Covered {
                from: ordinal(covered.first()),
                to: ordinal(covered.last()),
            },
            now: run.now,
        };
        let strategy = if full {
            Strategy::FullThreadSummary
        } else {
            Strategy::DeltaSinceTargetLastSeen
        };
        let items: Vec<&TurnItem> = items.iter().collect();
        let handoff = handoff::provider_handoff(route, &thread.id, strategy, &items, runs);
        let has_base = match input.start {
            SwitchStart::Message { merging } => !merging,
            SwitchStart::Queue => !full,
        };
        let base = seen.filter(|_| has_base);
        let transfer = SwitchTransfer {
            source_point: match source {
                Some(run) => rules::context_source_point_for_run(records, run),
                None => handoff::thread_source_point(&thread.id),
            },
            base_point: base.map(|run| rules::context_source_point_for_run(records, run)),
            from: from.clone(),
            to: target.clone(),
            created_by: run.created_by,
        };
        switch = Some(records_of(
            &run,
            handoff,
            transfer,
            input.ordinal,
            &covered,
            from,
        ));
    }

    let imported = if input.needs_full && !completed {
        imported(env, &run, &thread.id, &imported_items)
    } else {
        None
    };
    let imported = imported.map(|imported| {
        let shown = Shown {
            title: "Imported context",
            ordinal: input.ordinal,
            node_id: run.node_id,
            runs: &[],
            from: None,
            to: run.selection,
        };
        let item = handoff::handoff_item(&imported, &shown);
        (imported, item)
    });
    Ok(SwitchHandoffs { switch, imported })
}

/// `handoff` with its transfer and its item.
fn records_of(
    run: &HandoffRun<'_>,
    handoff: ContextHandoff,
    transfer: SwitchTransfer,
    ordinal: u64,
    covered: &[&Run],
    from: &ProviderInstanceId,
) -> SwitchHandoff {
    let shown = Shown {
        title: "Provider handoff",
        ordinal,
        node_id: run.node_id,
        runs: covered,
        from: Some(from),
        to: run.selection,
    };
    let item = handoff::handoff_item(&handoff, &shown);
    let transfer = handoff::switch_transfer(&handoff, transfer);
    SwitchHandoff {
        transfer: transfer.expect("the route names a transfer"),
        handoff,
        item,
    }
}

pub(crate) async fn restart(
    reads: &Arc<dyn Reads>,
    env: &Env,
    input: RestartHistory<'_>,
) -> Result<SwitchHandoff, HandoffError> {
    let RestartHistory {
        run,
        records,
        from,
        ordinal,
    } = input;
    let thread_id = &records.thread.id;
    ensure_told(&run, thread_id, HandoffStrategy::FullThreadSummary)?;
    let mut runs = records.runs.iter();
    let Some(stopped) = runs.find(|stopped| stopped.id == *run.run_id) else {
        let why = format!("Run {} was not found.", run.run_id);
        return Err(HandoffError::Refused(cause(why)));
    };
    let transfer_id = transfer_id(env, thread_id);
    let boundary = rules::context_boundary_ordinal(records);
    let kept = { records.runs.iter() }
        .filter(|run| run.ordinal >= boundary)
        .map(|run| Some(run.id.clone()));
    let kept = (boundary > 0).then(|| kept.collect());
    let items = items_of(reads, thread_id, kept).await?;
    let from_instance = &stopped.provider_instance_id;
    let to = &run.selection.instance_id;
    let covered = Covered {
        from: boundary.max(1),
        to: stopped.ordinal,
    };
    let shown: Vec<&Run> = { records.runs.iter() }
        .filter(|run| (covered.from..=covered.to).contains(&run.ordinal))
        .collect();
    let route = Route {
        id: handoff_id(env, thread_id, from_instance.as_str(), to),
        transfer_id: Some(transfer_id),
        thread_id: thread_id.clone(),
        target_run_id: stopped.id.clone(),
        from: vec![from.id.clone()],
        to: run.provider_thread_id.clone(),
        covered,
        now: run.now,
    };
    let items: Vec<&TurnItem> = items.iter().collect();
    let strategy = Strategy::FullThreadSummary;
    let handoff = handoff::provider_handoff(route, thread_id, strategy, &items, &records.runs);
    let transfer = SwitchTransfer {
        source_point: rules::context_source_point_for_run(records, stopped),
        base_point: None,
        from: from_instance.clone(),
        to: to.clone(),
        created_by: run.created_by,
    };
    Ok(records_of(
        &run,
        handoff,
        transfer,
        ordinal,
        &shown,
        from_instance,
    ))
}

/// A thread's own part of the history that a fork of it takes along
/// (`readOwnHistoryItems`).
pub(crate) struct Own {
    pub items: Vec<TurnItem>,
    /// The history was cleared, so nothing older belongs to it.
    pub cleared: bool,
}

pub(crate) async fn own_history(
    reads: &Arc<dyn Reads>,
    source: &ThreadRecords,
    through: u64,
    fork: &ThreadId,
) -> Result<Own, ReadError> {
    let taken: HashSet<RunId> = reads.fork_source_run_ids(fork).await?.into_iter().collect();
    let runs = source.runs.iter();
    let runs = runs.filter(|run| run.ordinal <= through && taken.contains(&run.id));
    let runs: Vec<Run> = runs
        .cloned()
        .map(|mut run| {
            // The fork keeps what its source took back later.
            if run.status == RunStatus::RolledBack {
                run.status = match run.started_at {
                    None => RunStatus::Cancelled,
                    Some(_) => RunStatus::Completed,
                };
            }
            run
        })
        .collect();
    let mut wanted: Vec<Option<RunId>> = runs.iter().map(|run| Some(run.id.clone())).collect();
    if source.thread.history_origin == Some(Some(HistoryOrigin::V1Import)) {
        wanted.push(None);
    }
    let mut kept = ThreadRecords::of(source.thread.clone());
    kept.turn_items = items_of(reads, &source.thread.id, Some(wanted)).await?;
    kept.runs = runs;
    let (boundary, items) = rules::turn_items_since_context_boundary(&kept);
    let items = items.into_iter().cloned().collect();
    Ok(Own {
        items: handoff::visible_items(&kept.runs, &source.attempts, items),
        cleared: boundary > 0,
    })
}

/// `readInheritedHandoffItems`
pub(crate) async fn inherited(
    reads: &Arc<dyn Reads>,
    thread: &Thread,
) -> Result<Vec<TurnItem>, ReadError> {
    let mut segments: Vec<Vec<TurnItem>> = Vec::new();
    let mut seen = HashSet::from([thread.id.clone()]);
    let mut current = thread.clone();
    while let Some(ForkedFrom::Run(forked)) = current.forked_from.clone() {
        if !seen.insert(forked.thread_id.clone()) {
            break;
        }
        let fields = [RecordField::Runs, RecordField::Attempts];
        let source = reads.thread_records(&forked.thread_id, &fields, RecordFilter::default());
        let source = match source.await {
            Ok(source) => source,
            Err(ReadError::NotFound(_)) => break,
            Err(error) => return Err(error),
        };
        let mut runs = source.runs.iter();
        let Some(run) = runs.find(|run| run.id == forked.run_id) else {
            break;
        };
        let own = own_history(reads, &source, run.ordinal, &current.id).await?;
        segments.push(own.items);
        if own.cleared {
            break;
        }
        current = source.thread;
    }
    Ok(segments.into_iter().rev().flatten().collect())
}
