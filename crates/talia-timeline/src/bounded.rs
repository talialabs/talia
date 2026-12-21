//! The projection a bounded snapshot carries: the newest rows that fit the
//! payload budget, and the records they need (`buildBoundedThreadProjection`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;
use talia_contracts::OrchestrationV2ContextHandoffStatus as HandoffStatus;
use talia_contracts::OrchestrationV2PlanArtifactProposedPlanStatus as PlanStatus;
use talia_contracts::OrchestrationV2RunStatus as RunStatus;
use talia_contracts::OrchestrationV2RuntimeRequestStatus as RequestStatus;
use talia_contracts::lit;
use talia_model::{Message, Plan, RunId, Timestamp, TurnItem};

use crate::item::{self, Item};
use crate::paging::{Cursor, Page, encoded_bytes, select_older, snapshot_row_bytes};
use crate::policy::PagePolicy;
use crate::projection::{Projection, Visibility, VisibleItem};
use crate::read::DetachedPrompt;

/// The window of a thread, and where the history before it is.
#[derive(Debug)]
pub struct Bounded {
    pub projection: Projection,
    pub history_cursor: Option<String>,
    pub has_more_history: bool,
    /// The newest local ordinal, so a client does not append an old update it
    /// has no row for.
    pub latest_local_turn_ordinal: Option<u64>,
    /// Loads the rows between a detached prompt and the window.
    pub history_gap_cursor: Option<String>,
}

struct PlanFacts<'a> {
    id: &'a str,
    run_id: Option<&'a RunId>,
    status: PlanStatus,
    todo_list: bool,
}

fn plan_facts(plan: &Plan) -> PlanFacts<'_> {
    use talia_contracts::OrchestrationV2PlanArtifact as Artifact;
    match plan {
        Artifact::ProposedPlan(plan) => PlanFacts {
            id: plan.id.as_str(),
            run_id: plan.run_id.as_ref(),
            status: plan.status,
            todo_list: false,
        },
        Artifact::TodoList(plan) => PlanFacts {
            id: plan.id.as_str(),
            run_id: plan.run_id.as_ref(),
            status: plan.status,
            todo_list: true,
        },
    }
}

/// A plan outside the control state keeps its identity, not its text.
fn without_plan_body(plan: &mut Plan) {
    use talia_contracts::OrchestrationV2PlanArtifact as Artifact;
    match plan {
        Artifact::ProposedPlan(plan) => {
            plan.markdown = String::new();
            plan.detail_in_turn_item = Some(Some(lit::True));
        }
        Artifact::TodoList(plan) => {
            plan.explanation = Some(None);
            plan.detail_in_turn_item = Some(Some(lit::True));
        }
    }
}

/// The plan of the newest run that still stands.
fn latest_todo_list(projection: &Projection) -> Option<String> {
    let ordinals: HashMap<&RunId, u64> = projection
        .runs
        .iter()
        .map(|run| (&run.id, run.ordinal))
        .collect();
    let mut latest: Option<(u64, &str)> = None;
    for plan in &projection.plans {
        let facts = plan_facts(plan);
        let Some(ordinal) = facts.run_id.and_then(|run| ordinals.get(run)).copied() else {
            continue;
        };
        if facts.todo_list
            && facts.status != PlanStatus::Superseded
            && latest.is_none_or(|(found, _)| ordinal >= found)
        {
            latest = Some((ordinal, facts.id));
        }
    }
    latest.map(|(_, id)| id.to_owned())
}

fn is_open_handoff(status: HandoffStatus) -> bool {
    matches!(status, HandoffStatus::Pending | HandoffStatus::Ready)
}

fn pending_request_ids(projection: &Projection) -> HashSet<String> {
    projection
        .runtime_requests
        .iter()
        .filter(|request| request.status == RequestStatus::Pending)
        .map(|request| request.id.to_string())
        .collect()
}

/// Rows a client needs even outside the window: interrupt requests, and the
/// cards it answers open questions from.
fn is_retained_dependency(item: &TurnItem, pending: &HashSet<String>) -> bool {
    match item {
        TurnItem::RunInterruptRequest(_) => true,
        TurnItem::UserInputRequest(card) => pending.contains(card.request_id.as_str()),
        TurnItem::ApprovalRequest(card) => pending.contains(card.request_id.as_str()),
        _ => false,
    }
}

pub(crate) fn is_local(row: &VisibleItem, projection: &Projection) -> bool {
    row.visibility == Visibility::Local || row.source_thread_id == projection.thread.id
}

/// The bytes of everything that is not paged.
fn control_bytes(projection: &mut Projection) -> usize {
    let messages = std::mem::take(&mut projection.messages);
    let turn_items = std::mem::take(&mut projection.turn_items);
    let visible = std::mem::take(&mut projection.visible_turn_items);
    let bytes = encoded_bytes(projection);
    projection.messages = messages;
    projection.turn_items = turn_items;
    projection.visible_turn_items = visible;
    bytes
}

/// Puts the prompt before a window of rows from later in its turn.
fn with_detached_prompt(
    window: Page,
    prompt: Option<&DetachedPrompt>,
    prompt_row: Option<&VisibleItem>,
    snapshot_sequence: u64,
) -> (Vec<VisibleItem>, Option<Cursor>, bool, Option<Cursor>) {
    let unchanged = |window: Page| {
        (
            window.items,
            window.next_cursor,
            window.has_more_history,
            None,
        )
    };
    let (Some(prompt), Some(prompt_row), Some(oldest)) =
        (prompt, prompt_row, window.items.first())
    else {
        return unchanged(window);
    };
    // The store checks turn starts against its wider window; this one can start
    // later, so the prompt must share the window's first run.
    let window_run = window.items.iter().find_map(|row| item::run_id(&row.item));
    if oldest.visibility != Visibility::Local
        || item::ordinal(&prompt.item) >= item::ordinal(&oldest.item)
        || window_run != item::run_id(&prompt.item)
        || window.items.iter().any(|row| item::is_user_turn(&row.item))
    {
        return unchanged(window);
    }
    let cursor_at = |row: &VisibleItem| Cursor {
        position: 0,
        ordinal: Some(item::ordinal(&row.item)),
        ..Cursor::before(snapshot_sequence, row)
    };
    let gap = window
        .next_cursor
        .clone()
        .unwrap_or_else(|| cursor_at(oldest));
    let next = prompt.has_earlier.then(|| cursor_at(prompt_row));
    let mut items = Vec::with_capacity(window.items.len() + 1);
    items.push(prompt_row.clone());
    items.extend(window.items);
    (items, next, prompt.has_earlier, Some(gap))
}

fn newer(left: (&Timestamp, &str), right: (&Timestamp, &str)) -> std::cmp::Ordering {
    // JavaScript's `<` on the ids compares UTF-16 units.
    left.0
        .cmp(right.0)
        .then_with(|| left.1.encode_utf16().cmp(right.1.encode_utf16()))
}

fn pending_task_run(task: &impl serde::Serialize) -> Option<String> {
    let value = serde_json::to_value(task).ok()?;
    value.get("runId").and_then(Value::as_str).map(str::to_owned)
}

/// The messages the window's rows and the thread's controls refer to.
fn retained_messages(
    projection: &mut Projection,
    turn_items: &[Item],
    prune: bool,
) -> Vec<Message> {
    let mut ids: HashSet<String> = HashSet::new();
    let mut item_runs: HashSet<String> = HashSet::new();
    for item in turn_items {
        if let Some(id) = item::message_id(item) {
            ids.insert(id.to_string());
        }
        if let Some(run) = item::run_id(item) {
            item_runs.insert(run.to_string());
        }
    }

    let latest_run = projection
        .runs
        .iter()
        .reduce(|latest, run| {
            if run.ordinal > latest.ordinal {
                run
            } else {
                latest
            }
        })
        .map(|run| run.id.clone());
    let mut runs: HashSet<String> = HashSet::new();
    for run in &projection.runs {
        let active_or_queued = matches!(
            run.status,
            RunStatus::Preparing
                | RunStatus::Starting
                | RunStatus::Running
                | RunStatus::Waiting
                | RunStatus::Queued
        );
        if Some(&run.id) == latest_run.as_ref() || active_or_queued {
            runs.insert(run.id.to_string());
            ids.insert(run.user_message_id.to_string());
        }
    }

    let messages = std::mem::take(&mut projection.messages);
    let is_workflow_script = |message: &Message| message.workflow_script == Some(Some(true));
    let in_runs = |runs: &HashSet<String>, message: &Message| {
        message
            .run_id
            .as_ref()
            .is_some_and(|run| runs.contains(run.as_str()))
    };
    if !prune {
        return messages
            .into_iter()
            .filter(|message| {
                ids.contains(message.id.as_str())
                    || in_runs(&runs, message)
                    || matches!(message.delegated_completion, Some(Some(_)))
                    || is_workflow_script(message)
            })
            .collect();
    }

    let mut reply_runs = runs;
    for provider_thread in &projection.provider_threads {
        let tasks = provider_thread
            .pending_background_tasks
            .as_ref()
            .and_then(Option::as_ref);
        reply_runs.extend(tasks.into_iter().flatten().filter_map(pending_task_run));
    }
    for checkpoint in &projection.checkpoints {
        reply_runs.extend(checkpoint.run_id.as_ref().map(ToString::to_string));
    }
    for handoff in &projection.context_handoffs {
        ids.extend(handoff.summary_message_id.as_ref().map(ToString::to_string));
    }
    for run in &projection.runs {
        let delivery = run
            .delegated_completion
            .as_ref()
            .and_then(Option::as_ref)
            .and_then(|cohort| cohort.delivery.as_ref());
        ids.extend(delivery.map(|delivery| delivery.message_id.to_string()));
        if reply_runs.contains(run.id.as_str()) || item_runs.contains(run.id.as_str()) {
            ids.insert(run.user_message_id.to_string());
        }
    }

    // The newest reply of each run by time and id, as the store's prune picks.
    let mut latest_reply: HashMap<&str, &Message> = HashMap::new();
    let mut latest_user: Option<&Message> = None;
    let mut first_user: Option<&Message> = None;
    let keep_first_user = is_provider_native_subagent(projection);
    for message in &messages {
        use talia_contracts::OrchestrationV2ConversationMessageRole as Role;
        if message.role == Role::User {
            if latest_user.is_none_or(|current| {
                newer(
                    (&message.updated_at, message.id.as_str()),
                    (&current.updated_at, current.id.as_str()),
                )
                .is_gt()
            }) {
                latest_user = Some(message);
            }
            if keep_first_user
                && first_user.is_none_or(|current| {
                    newer(
                        (&message.created_at, message.id.as_str()),
                        (&current.created_at, current.id.as_str()),
                    )
                    .is_lt()
                })
            {
                first_user = Some(message);
            }
        }
        if message.role == Role::Assistant
            && !message.streaming
            && let Some(run) = &message.run_id
            && reply_runs.contains(run.as_str())
            && latest_reply.get(run.as_str()).is_none_or(|current| {
                newer(
                    (&message.created_at, message.id.as_str()),
                    (&current.created_at, current.id.as_str()),
                )
                .is_gt()
            })
        {
            latest_reply.insert(run.as_str(), message);
        }
    }
    ids.extend(latest_user.map(|message| message.id.to_string()));
    ids.extend(first_user.map(|message| message.id.to_string()));
    ids.extend(latest_reply.values().map(|message| message.id.to_string()));

    messages
        .into_iter()
        .filter(|message| {
            use talia_contracts::OrchestrationV2ConversationMessageRole as Role;
            ids.contains(message.id.as_str())
                || message.streaming
                || (message.role == Role::User && in_runs(&reply_runs, message))
                || is_workflow_script(message)
        })
        .collect()
}

fn is_provider_native_subagent(projection: &Projection) -> bool {
    use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
    use talia_contracts::OrchestrationV2CreationSource as Source;
    projection.thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        && projection.thread.creation_source == Source::Provider
}

/// `buildBoundedThreadProjection`, of a projection already cut for the wire.
pub fn bounded(
    mut projection: Projection,
    snapshot_sequence: u64,
    policy: &PagePolicy,
    prune_off_window_messages: bool,
    detached_prompt: Option<&DetachedPrompt>,
) -> Bounded {
    let latest_todo_list = latest_todo_list(&projection);
    let keeps_body = |facts: &PlanFacts<'_>| {
        facts.status == PlanStatus::Active || Some(facts.id) == latest_todo_list.as_deref()
    };
    let all_plans = projection.plans.clone();
    let all_handoffs = projection.context_handoffs.clone();
    projection
        .plans
        .retain(|plan| keeps_body(&plan_facts(plan)));
    projection
        .context_handoffs
        .retain(|handoff| is_open_handoff(handoff.status));
    let latest_local_turn_ordinal = projection
        .turn_items
        .iter()
        .map(|item| item::ordinal(item))
        .max();

    let pending = pending_request_ids(&projection);
    let reserve: usize = projection
        .turn_items
        .iter()
        .filter(|item| is_retained_dependency(item, &pending))
        .map(|item| encoded_bytes(&**item))
        .sum();
    // Control state cannot be paged, so the window keeps half the budget.
    let control = control_bytes(&mut projection);
    let budget = policy
        .max_encoded_bytes
        .checked_sub(reserve)
        .and_then(|left| left.checked_sub(control + 1_024))
        .unwrap_or(0)
        .max((policy.max_encoded_bytes / 2).saturating_sub(reserve));

    let thread_id = projection.thread.id.clone();
    let prompt_row = detached_prompt.map(|prompt| VisibleItem::local(0, Arc::clone(&prompt.item)));
    let prompt_bytes = prompt_row
        .as_ref()
        .map_or(0, |row| snapshot_row_bytes(row, &thread_id));
    let row_bytes = |row: &VisibleItem| snapshot_row_bytes(row, &thread_id);
    let rows = std::mem::take(&mut projection.visible_turn_items);
    let select = |max_encoded_bytes: usize| {
        let policy = PagePolicy {
            max_encoded_bytes,
            ..*policy
        };
        select_older(
            &rows,
            rows.len(),
            snapshot_sequence,
            &policy,
            row_bytes,
            None,
        )
    };
    let with_prompt = select(budget.saturating_sub(prompt_bytes));
    // The newest row is always taken; when it leaves no room, the prompt stays
    // behind the top cursor and the window keeps the whole budget.
    let prompt_fits = prompt_row.is_some()
        && with_prompt.items.iter().map(&row_bytes).sum::<usize>() + prompt_bytes <= budget;
    let recent = if prompt_fits || prompt_row.is_none() {
        with_prompt
    } else {
        select(budget)
    };
    let (mut visible, next_cursor, has_more_history, gap) = with_detached_prompt(
        recent,
        detached_prompt.filter(|_| prompt_fits),
        prompt_row.as_ref(),
        snapshot_sequence,
    );
    for (position, row) in visible.iter_mut().enumerate() {
        row.position = position as u64;
    }

    // The window's local items, then the dependencies it does not show.
    let mut turn_items: Vec<Item> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut put = |item: &Item| {
        let id = item::id(item).to_string();
        match at.get(&id) {
            Some(&index) => turn_items[index] = Arc::clone(item),
            None => {
                at.insert(id, turn_items.len());
                turn_items.push(Arc::clone(item));
            }
        }
    };
    let mut visible_local = HashSet::new();
    for row in visible.iter().filter(|row| is_local(row, &projection)) {
        visible_local.insert(row.source_item_id.clone());
        put(&row.item);
    }
    for item in &projection.turn_items {
        if is_retained_dependency(item, &pending) && !visible_local.contains(item::id(item)) {
            put(item);
        }
    }

    // Retention reads the handoffs of the control state, before the window's
    // older ones join them.
    projection.messages =
        retained_messages(&mut projection, &turn_items, prune_off_window_messages);

    let visible_plans: HashSet<&str> = turn_items
        .iter()
        .filter_map(|item| match &**item {
            TurnItem::ProposedPlan(card) => Some(card.plan_id.as_str()),
            TurnItem::TodoList(card) => Some(card.plan_id.as_str()),
            _ => None,
        })
        .collect();
    let visible_handoffs: HashSet<&str> = turn_items
        .iter()
        .filter_map(|item| match &**item {
            TurnItem::Handoff(card) => Some(card.context_handoff_id.as_str()),
            _ => None,
        })
        .collect();
    projection.plans = all_plans
        .into_iter()
        .filter_map(|mut plan| {
            let facts = plan_facts(&plan);
            if keeps_body(&facts) {
                Some(plan)
            } else if visible_plans.contains(facts.id) {
                without_plan_body(&mut plan);
                Some(plan)
            } else {
                None
            }
        })
        .collect();
    projection.context_handoffs = all_handoffs
        .into_iter()
        .filter_map(|mut handoff| {
            if is_open_handoff(handoff.status) {
                Some(handoff)
            } else if visible_handoffs.contains(handoff.id.as_str()) {
                handoff.summary_text = String::new();
                handoff.detail_in_turn_item = Some(Some(lit::True));
                Some(handoff)
            } else {
                None
            }
        })
        .collect();

    projection.turn_items = turn_items;
    projection.visible_turn_items = visible;

    Bounded {
        projection,
        history_cursor: next_cursor.map(|cursor| cursor.encode()),
        has_more_history,
        latest_local_turn_ordinal,
        history_gap_cursor: gap.map(|cursor| cursor.encode()),
    }
}
