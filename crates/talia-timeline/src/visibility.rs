//! Which items a timeline shows, and what a fork inherits
//! (`orchestrationV2Timeline.ts`, `ProjectionStore.ts:2114-2340`).

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    OrchestrationV2RunAttemptStatus as AttemptStatus, OrchestrationV2RunStatus as RunStatus,
    OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2ThreadProjectionVisibleTurnItemsItemVisibility as Visibility,
    OrchestrationV2UserMessageInputIntent as Intent,
    OrchestrationV2ThreadHistoryOrigin as HistoryOrigin,
};
use talia_model::{NodeId, Run, RunAttempt, RunId, Thread, ThreadId, TurnItem};

use crate::item::{self, Item};
use crate::projection::{Projection, VisibleItem};

/// A run whose queued message has not been delivered.
fn is_held(run: &Run) -> bool {
    run.status == RunStatus::Queued
        || (run.status == RunStatus::Cancelled && run.started_at.is_none())
}

/// `createOrchestrationV2TurnItemVisibility`: hides rolled-back runs, queued
/// input that never ran, and the interrupt notes of superseded attempts.
pub struct ItemVisibility {
    /// Only the runs whose status hides something.
    statuses: HashMap<RunId, RunStatus>,
    superseded_roots: HashMap<RunId, HashSet<NodeId>>,
    interrupt_runs: HashSet<Option<RunId>>,
}

impl ItemVisibility {
    pub fn new<'a>(
        runs: impl IntoIterator<Item = (&'a Run, RunStatus)>,
        attempts: &[RunAttempt],
        items: &[Item],
    ) -> Self {
        let mut statuses = HashMap::new();
        for (run, status) in runs {
            if status == RunStatus::RolledBack
                || is_held(&Run {
                    status,
                    ..run.clone()
                })
            {
                statuses.insert(run.id.clone(), status);
            } else {
                statuses.remove(&run.id);
            }
        }
        let mut superseded_roots: HashMap<RunId, HashSet<NodeId>> = HashMap::new();
        for attempt in attempts {
            if attempt.status == AttemptStatus::Superseded {
                superseded_roots
                    .entry(attempt.run_id.clone())
                    .or_default()
                    .insert(attempt.root_node_id.clone());
            }
        }
        let interrupt_runs = if superseded_roots.is_empty() {
            HashSet::new()
        } else {
            items
                .iter()
                .filter(|item| {
                    matches!(item.as_ref(), TurnItem::RunInterruptRequest(_))
                        && item::status(item) != ItemStatus::Cancelled
                })
                .map(|item| item::run_id(item).cloned())
                .collect()
        };
        Self {
            statuses,
            superseded_roots,
            interrupt_runs,
        }
    }

    pub fn of(projection: &Projection) -> Self {
        Self::new(
            projection.runs.iter().map(|run| (run, run.status)),
            &projection.attempts,
            &projection.turn_items,
        )
    }

    pub fn shows(&self, item: &TurnItem) -> bool {
        if self.statuses.is_empty() && self.superseded_roots.is_empty() {
            return true;
        }
        let status = item::run_id(item).and_then(|id| self.statuses.get(id));
        if status == Some(&RunStatus::RolledBack) {
            return false;
        }
        if matches!(status, Some(RunStatus::Queued | RunStatus::Cancelled))
            && matches!(item, TurnItem::UserMessage(message)
                if message.input_intent == Intent::QueuedTurn)
        {
            return false;
        }
        if let (TurnItem::RunInterruptResult(_), Some(run), Some(node)) =
            (item, item::run_id(item), item::node_id(item))
        {
            let superseded = self
                .superseded_roots
                .get(run)
                .is_some_and(|roots| roots.contains(node));
            if superseded && !self.interrupt_runs.contains(&Some(run.clone())) {
                return false;
            }
        }
        true
    }
}

/// The thread's own rows (`activeLocalTurnItems`).
pub fn local_rows(projection: &Projection) -> Vec<VisibleItem> {
    let visibility = ItemVisibility::of(projection);
    projection
        .turn_items
        .iter()
        .filter(|item| visibility.shows(item))
        .enumerate()
        .map(|(position, item)| VisibleItem::local(position, item.clone()))
        .collect()
}

/// The run a fork inherits history through. Side chats show only their own.
pub struct InheritedFork {
    pub thread_id: ThreadId,
    pub run_id: RunId,
}

pub fn inherited_fork(thread: &Thread) -> Option<InheritedFork> {
    use talia_contracts::OrchestrationV2AppThreadForkedFrom as ForkedFrom;
    if thread.lineage.side_chat == Some(Some(true)) {
        return None;
    }
    match thread.forked_from.as_ref()? {
        ForkedFrom::Run(run) => Some(InheritedFork {
            thread_id: run.thread_id.clone(),
            run_id: run.run_id.clone(),
        }),
        _ => None,
    }
}

/// The rows a fork takes from its source (`visibleTurnItemsThroughRun`).
fn rows_through_run(
    source: &Projection,
    source_run_id: &RunId,
    inherited_run_ids: &[RunId],
) -> Vec<VisibleItem> {
    let Some(source_ordinal) = source
        .runs
        .iter()
        .find(|run| run.id == *source_run_id)
        .map(|run| run.ordinal)
    else {
        return Vec::new();
    };
    let inherited: HashSet<&RunId> = inherited_run_ids.iter().collect();
    let ordinals: HashMap<&RunId, u64> = source
        .runs
        .iter()
        .filter(|run| inherited.contains(&run.id))
        .map(|run| (&run.id, run.ordinal))
        .collect();
    // Run ordinals enforce the fork cutoff, so a later rollback hides nothing
    // here; the input of a cancelled attempt stays hidden.
    let cancelled: HashSet<&RunId> = source
        .attempts
        .iter()
        .filter(|attempt| attempt.status == AttemptStatus::Cancelled)
        .map(|attempt| &attempt.run_id)
        .collect();
    let visibility = ItemVisibility::new(
        source.runs.iter().filter_map(|run| {
            if run.status != RunStatus::RolledBack {
                Some((run, run.status))
            } else if cancelled.contains(&run.id) {
                Some((run, RunStatus::Cancelled))
            } else {
                None
            }
        }),
        &source.attempts,
        &source.turn_items,
    );
    let prefix = source
        .visible_turn_items
        .iter()
        .filter(|row| {
            *item::thread_id(&row.item) != source.thread.id
                || matches!(row.item.as_ref(), TurnItem::Fork(_))
        })
        .map(|row| VisibleItem {
            visibility: Visibility::Inherited,
            ..row.clone()
        });
    let local = source
        .turn_items
        .iter()
        .filter(|item| {
            visibility.shows(item)
                && match item::run_id(item) {
                    None => {
                        source.thread.history_origin
                            == Some(Some(HistoryOrigin::V1Import))
                    }
                    Some(run) => ordinals
                        .get(run)
                        .is_some_and(|ordinal| *ordinal <= source_ordinal),
                }
        })
        .map(|item| VisibleItem {
            visibility: Visibility::Inherited,
            ..VisibleItem::local(0, item.clone())
        });
    prefix.chain(local).collect()
}

/// The synthetic row that says where a fork came from.
fn fork_marker(
    thread: &Thread,
    fork: &InheritedFork,
) -> Result<Item, serde_json::Error> {
    let created_at = thread.created_at;
    let item = serde_json::from_value(serde_json::json!({
        "id": format!("turn-item:fork:{}", thread.id.as_str()),
        "threadId": thread.id,
        "runId": null,
        "nodeId": null,
        "providerTurnId": null,
        "nativeItemRef": null,
        "parentItemId": null,
        "ordinal": 0,
        "status": "completed",
        "title": "Forked from conversation",
        "startedAt": null,
        "completedAt": created_at,
        "updatedAt": created_at,
        "type": "fork",
        "source": { "type": "run", "threadId": fork.thread_id, "runId": fork.run_id },
        "targetThreadId": thread.id,
    }))?;
    Ok(Item::new(item))
}

/// Where a fork's inherited rows come from.
pub enum Inherited<'a> {
    Source {
        projection: &'a Projection,
        run_ids: &'a [RunId],
    },
    /// The rows are not read; only their number places the local ones.
    Counted(usize),
}

/// `buildVisibleTurnItems`.
pub fn visible_rows(
    projection: &Projection,
    inherited: Option<Inherited<'_>>,
) -> Result<Vec<VisibleItem>, serde_json::Error> {
    let (Some(fork), Some(inherited)) = (inherited_fork(&projection.thread), inherited) else {
        return Ok(local_rows(projection));
    };
    let (mut rows, offset) = match inherited {
        Inherited::Source {
            projection: source,
            run_ids,
        } => (rows_through_run(source, &fork.run_id, run_ids), 0),
        Inherited::Counted(count) => (Vec::new(), count),
    };
    let marker = fork_marker(&projection.thread, &fork)?;
    rows.push(VisibleItem {
        position: 0,
        visibility: Visibility::Synthetic,
        source_thread_id: fork.thread_id.clone(),
        source_item_id: item::id(&marker).clone(),
        item: marker,
    });
    rows.extend(local_rows(projection));
    for (position, row) in rows.iter_mut().enumerate() {
        row.position = (offset + position) as u64;
    }
    Ok(rows)
}
