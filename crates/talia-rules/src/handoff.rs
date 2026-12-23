//! The records with which one agent hands a conversation to another: what it is
//! told, where that came from and what the timeline shows
//! (`ContextHandoffService.ts`, and the literals around its callers in
//! `Orchestrator.ts`). Ids are drawn by the caller.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2ContextHandoffCoveredRunOrdinals as Covered,
    OrchestrationV2ContextHandoffHistory as History,
    OrchestrationV2ContextHandoffStatus as HandoffStatus,
    OrchestrationV2ContextHandoffStrategy as Strategy,
    OrchestrationV2ContextSourcePoint as SourcePoint,
    OrchestrationV2ContextTransferResolution as Resolution,
    OrchestrationV2ContextTransferResolutionVariant1 as Portable,
    OrchestrationV2ContextTransferResolutionVariant2 as Delta,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2RunAttemptStatus as AttemptStatus,
    OrchestrationV2TurnItemHandoff as HandoffItem,
    OrchestrationV2TurnItemHandoffStrategy as ItemStrategy,
    OrchestrationV2TurnItemStatus as ItemStatus,
    OrchestrationV2UserMessageInputIntent as InputIntent,
};
use talia_model::*;
use talia_prims::js;

pub use talia_contracts::OrchestrationV2ContextHandoffCoveredRunOrdinals as CoveredRuns;

use crate::history::{self, Omitted};
use crate::turn_items::TurnItemFields;

/// Who hands over to whom.
#[derive(Clone, Debug)]
pub struct Route {
    pub id: ContextHandoffId,
    pub transfer_id: Option<ContextTransferId>,
    /// The thread whose agent is told.
    pub thread_id: ThreadId,
    pub target_run_id: RunId,
    pub from: Vec<ProviderThreadId>,
    pub to: ProviderThreadId,
    pub covered: Covered,
    pub now: Timestamp,
}

impl Route {
    fn handoff(
        self,
        strategy: Strategy,
        summary: String,
        history: Option<History>,
    ) -> ContextHandoff {
        ContextHandoff {
            id: self.id,
            transfer_id: Some(self.transfer_id),
            thread_id: self.thread_id,
            target_run_id: self.target_run_id,
            from_provider_thread_ids: self.from,
            to_provider_thread_id: self.to,
            covered_run_ordinals: self.covered,
            strategy,
            status: HandoffStatus::Ready,
            summary_message_id: None,
            summary_text: summary,
            history: history.map(Some),
            delivery: None,
            detail_in_turn_item: None,
            created_by_provider_instance_id: None,
            created_at: self.now,
            updated_at: self.now,
        }
    }

    /// `messages` within the cap, and the coverage line for `items` of `source`.
    fn select(
        &self,
        source: &ThreadId,
        items: &[&TurnItem],
        messages: Vec<HistoricalMessage>,
    ) -> (history::Selection, String) {
        let Covered { from, to } = self.covered;
        let first = items.first().map(|item| item.id());
        let last = items.last().map(|item| item.id());
        let coverage = history::coverage(source, from, to, first, last);
        let none = Omitted::default();
        let picked = history::select(messages, &coverage, &none, history::byte_cap());
        (picked, coverage)
    }
}

fn stored(picked: history::Selection, coverage: String) -> Option<History> {
    Some(History {
        messages: picked.messages,
        coverage,
        omitted_items: picked.omitted,
        omitted_item_ids: Some(Some(picked.omitted_ids)),
    })
}

fn said(item: &TurnItem) -> Option<HistoricalMessage> {
    history::historical_message(&history::with_context_sources(item), false)
}

/// The work of one agent for the next one (`prepareProviderHandoff`). `source`
/// is the thread where omitted items are found, `runs` that thread's runs.
#[must_use]
pub fn provider_handoff(
    route: Route,
    source: &ThreadId,
    strategy: Strategy,
    items: &[&TurnItem],
    runs: &[Run],
) -> ContextHandoff {
    let runs: HashMap<&RunId, &Run> = runs.iter().map(|run| (&run.id, run)).collect();
    let messages = items.iter().filter_map(|item| {
        let mut message = said(item)?;
        if let Some(run) = item.run_id().and_then(|id| runs.get(id)) {
            message.run_status = Some(Some(run.status.as_str().to_owned()));
            let resumes = matches!(run.usage_limit_continuation_of_run_id, Some(Some(_)));
            if let TurnItem::UserMessage(item) = item
                && resumes
                && item.message_id == run.user_message_id
            {
                message.usage_limit_resume = Some(Some(true));
            }
        }
        Some(message)
    });
    let (picked, coverage) = route.select(source, items, messages.collect());
    let summary = history::render(&picked.messages, &picked.context);
    route.handoff(strategy, summary, stored(picked, coverage))
}

/// What an imported thread held before it came here (`prepareLegacyImport`).
/// The covered runs of `route` are `1` to `1`.
#[must_use]
pub fn legacy_import(route: Route, items: &[&TurnItem]) -> ContextHandoff {
    let messages = items.iter();
    let messages = messages.filter_map(|item| history::historical_message(item, false));
    let (picked, coverage) = route.select(&route.thread_id, items, messages.collect());
    let summary = legacy_import_summary(items);
    route.handoff(Strategy::ManualContext, summary, stored(picked, coverage))
}

/// What a fork did, for the thread it is merged back into
/// (`prepareForkDelta`).
#[must_use]
pub fn fork_delta(route: Route, source: &ThreadId, items: &[&TurnItem]) -> ContextHandoff {
    let messages = items.iter().filter_map(|item| said(item));
    let (picked, coverage) = route.select(source, items, messages.collect());
    let Covered { from, to } = route.covered;
    let mut lines = vec![
        "Merge-back context from forked conversation.".to_owned(),
        format!("Source thread: {source}"),
        format!("Target thread: {}", route.thread_id),
        format!("Covered fork runs: {from}-{to}"),
        String::new(),
        "Fork delta:".to_owned(),
    ];
    let before = lines.len();
    lines.extend(items.iter().filter_map(|item| digest_line(item)));
    if lines.len() == before {
        lines.push("- No user-visible delta items.".to_owned());
    }
    let summary = lines.join("\n");
    route.handoff(
        Strategy::ForkDeltaSummary,
        summary,
        stored(picked, coverage),
    )
}

/// What the main thread did beside a side chat (`prepareSideChatContext`).
/// `digest` holds [`digest_line`]s, oldest first.
#[must_use]
pub fn side_chat(route: Route, parent: &ThreadId, digest: &[String]) -> ContextHandoff {
    let summary = side_chat_context(parent, digest);
    route.handoff(Strategy::ManualContext, summary, None)
}

/// The runs `items` belong to (`visibleDeltaRunOrdinals`).
#[must_use]
pub fn covered_ordinals<'a>(
    runs: &[Run],
    run_ids: impl IntoIterator<Item = Option<&'a RunId>>,
) -> Covered {
    let ordinals: HashMap<&RunId, u64> = runs.iter().map(|run| (&run.id, run.ordinal)).collect();
    let found = run_ids.into_iter().flatten();
    let found: Vec<u64> = found.filter_map(|id| ordinals.get(id).copied()).collect();
    Covered {
        from: found.iter().min().copied().unwrap_or(1),
        to: found.iter().max().copied().unwrap_or(1),
    }
}

/// The items that are part of the conversation: without those of rolled-back
/// runs, of queued messages that never ran, and the interrupt notes of attempts
/// that a restart replaced (`visibleConversationItems`).
#[must_use]
pub fn visible_items(
    runs: &[Run],
    attempts: &[RunAttempt],
    mut items: Vec<TurnItem>,
) -> Vec<TurnItem> {
    let runs: HashMap<&RunId, &Run> = runs.iter().map(|run| (&run.id, run)).collect();
    let replaced: HashSet<(&RunId, &NodeId)> = { attempts.iter() }
        .filter(|attempt| attempt.status == AttemptStatus::Superseded)
        .map(|attempt| (&attempt.run_id, &attempt.root_node_id))
        .collect();
    let stopped: HashSet<Option<RunId>> = { items.iter() }
        .filter(|item| {
            matches!(item, TurnItem::RunInterruptRequest(_))
                && item.status() != ItemStatus::Cancelled
        })
        .map(|item| item.run_id().cloned())
        .collect();
    items.retain(|item| {
        let run_id = item.run_id();
        let run = run_id.and_then(|id| runs.get(id));
        let never_ran = run.is_some_and(|run| {
            run.status == RunStatus::Queued
                || (run.status == RunStatus::Cancelled && run.started_at.is_none())
        });
        if run.is_some_and(|run| run.status == RunStatus::RolledBack) {
            return false;
        }
        match item {
            TurnItem::UserMessage(item) if never_ran => {
                item.input_intent != InputIntent::QueuedTurn
            }
            TurnItem::RunInterruptResult(_) => {
                let place = run_id.zip(item.node_id());
                !place.is_some_and(|place| replaced.contains(&place))
                    || stopped.contains(&run_id.cloned())
            }
            _ => true,
        }
    });
    items
}

fn compact_text(text: &str) -> String {
    const MOST: usize = 240;
    let words = text.split(js::is_js_whitespace);
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let compacted = words.join(" ");
    if js::utf16_len(&compacted) <= MOST {
        return compacted;
    }
    let cut = js::slice(&compacted, 0, Some(MOST as i64 - 3));
    format!("{}...", history::half_at_end(&cut))
}

/// The item types [`digest_line`] has a line for.
pub const DIGEST_TYPES: [&str; 6] = [
    "user_message",
    "assistant_message",
    "command_execution",
    "file_change",
    "checkpoint",
    "handoff",
];

/// One item in a line, `None` for a type that has none (`summarizeDeltaItem`).
#[must_use]
pub fn digest_line(item: &TurnItem) -> Option<String> {
    Some(match item {
        TurnItem::UserMessage(item) => format!("- User: {}", compact_text(&item.text)),
        TurnItem::AssistantMessage(item) => format!("- Assistant: {}", compact_text(&item.text)),
        TurnItem::CommandExecution(item) => format!("- Command: {}", compact_text(&item.input)),
        TurnItem::FileChange(item) => {
            format!(
                "- File change: {}",
                compact_text(&history::changed_paths(item))
            )
        }
        TurnItem::Checkpoint(item) => format!("- Checkpoint: {} files", item.files.len()),
        TurnItem::Handoff(item) => {
            let summary = item.summary.as_ref().and_then(Option::as_deref);
            let summary = summary.unwrap_or_else(|| item.strategy.as_str());
            format!("- Handoff: {}", compact_text(summary))
        }
        _ => return None,
    })
}

/// `SIDE_CHAT_CONTEXT_MAX_CHARS`, in UTF-16 units.
pub const SIDE_CHAT_CONTEXT_MAX: usize = 8_000;

/// `makeSideChatContext`: the newest lines that fit, oldest first.
fn side_chat_context(parent: &ThreadId, digest: &[String]) -> String {
    const FRAMING: &str = "You are in a side chat beside the main thread. The main thread may still be running in the same worktree. Answer the user's questions; do not continue or redo the main thread's task.";
    const HEADER: &str = "Main thread activity since this side chat's starting point:";
    const TRUNCATED: &str = "- Earlier items truncated.";
    let footer =
        format!("Use t3_thread_read on thread {parent} to see the main thread's live state.");
    let fixed = [FRAMING, "", HEADER, TRUNCATED, "", &footer].join("\n");
    let mut left = SIDE_CHAT_CONTEXT_MAX.saturating_sub(js::utf16_len(&fixed));
    let mut kept: Vec<&str> = Vec::new();
    let mut omitted = false;
    for line in digest.iter().rev() {
        let size = js::utf16_len(line) + 1;
        if size > left {
            omitted = true;
            break;
        }
        kept.push(line);
        left -= size;
    }
    let mut lines = vec![FRAMING];
    if !kept.is_empty() {
        lines.extend(["", HEADER]);
        lines.extend(omitted.then_some(TRUNCATED));
        lines.extend(kept.into_iter().rev());
    }
    lines.extend(["", &footer]);
    lines.join("\n")
}

/// `makeLegacyImportSummary`: the newest messages, whole while they fit.
fn legacy_import_summary(items: &[&TurnItem]) -> String {
    const HEADER: &str = "Imported conversation history from before this thread ran here. Use it as context; do not repeat it unless the user asks.";
    const MOST: i64 = 32_000;
    let mut left = MOST - js::utf16_len(HEADER) as i64 - 2;
    let mut selected: Vec<String> = Vec::new();
    for item in items.iter().rev() {
        let (label, body) = match item {
            TurnItem::UserMessage(item) => ("User", &item.text),
            TurnItem::AssistantMessage(item) => ("Assistant", &item.text),
            _ => continue,
        };
        if left <= 0 {
            break;
        }
        let whole = format!("{label}:\n{body}");
        let size = js::utf16_len(&whole) as i64;
        if size <= left {
            selected.push(whole);
            left -= size + 2;
            continue;
        }
        let prefix = format!("{label}:\n... ");
        let room = left - js::utf16_len(&prefix) as i64;
        if room > 0 {
            let end = end_of_message(body, room);
            if !end.is_empty() {
                selected.push(format!("{prefix}{end}"));
            }
        }
        break;
    }
    selected.push(HEADER.to_owned());
    selected.reverse();
    selected.join("\n\n")
}

/// The last `room` units of a message, from the next word on.
fn end_of_message(body: &str, room: i64) -> String {
    let start = (js::utf16_len(body) as i64 - room).max(0);
    let is_space = |at: i64| {
        let unit = js::slice(body, at, Some(at + 1));
        unit.chars().next().is_some_and(js::is_js_whitespace)
    };
    let mut tail = js::slice(body, start, None);
    if start > 0
        && !is_space(start - 1)
        && !is_space(start)
        && let Some(word) = tail.find(js::is_js_whitespace)
    {
        tail = tail[word..].to_owned().into();
    } else if start > 0 {
        let before = js::slice(body, start - 1, Some(start));
        // Half of a character whose other half was cut off.
        if history::half_at_end(&before).is_empty() {
            tail = history::without_half_at_start(&tail).to_owned().into();
        }
    }
    js::trim_start(&tail).to_owned()
}

/// The transfer of a provider switch, which the run takes at once.
#[derive(Clone, Debug)]
pub struct SwitchTransfer {
    pub source_point: SourcePoint,
    pub base_point: Option<SourcePoint>,
    pub from: ProviderInstanceId,
    pub to: ProviderInstanceId,
    pub created_by: Actor,
}

/// The transfer that `handoff` belongs to, `None` for a handoff without one.
#[must_use]
pub fn switch_transfer(
    handoff: &ContextHandoff,
    switch: SwitchTransfer,
) -> Option<ContextTransfer> {
    let context_handoff_id = handoff.id.clone();
    let resolution = if handoff.strategy == Strategy::FullThreadSummary {
        Resolution::Variant1(Portable {
            strategy: Default::default(),
            context_handoff_id,
        })
    } else {
        Resolution::Variant2(Delta {
            strategy: Default::default(),
            context_handoff_id,
        })
    };
    let now = handoff.created_at;
    Some(ContextTransfer {
        id: handoff.transfer_id.clone().flatten()?,
        r#type: TransferType::ProviderHandoff,
        source_thread_id: handoff.thread_id.clone(),
        target_thread_id: handoff.thread_id.clone(),
        source_point: switch.source_point,
        base_point: switch.base_point,
        source_provider_instance_id: Some(switch.from),
        source_token_usage: None,
        target_provider_instance_id: Some(switch.to),
        target_run_id: Some(handoff.target_run_id.clone()),
        status: TransferStatus::Consumed,
        resolution: Some(resolution),
        created_by: switch.created_by,
        error: None,
        created_at: now,
        updated_at: now,
        consumed_at: Some(now),
    })
}

/// A source point that names a thread and nothing in it.
#[must_use]
pub fn thread_source_point(thread_id: &ThreadId) -> SourcePoint {
    SourcePoint {
        thread_id: thread_id.clone(),
        run_id: None,
        checkpoint_id: None,
        turn_item_id: None,
        provider_thread_ref: None,
        provider_turn_ref: None,
    }
}

/// Where the timeline shows a handoff, and as what.
#[derive(Clone, Debug)]
pub struct Shown<'a> {
    pub title: &'a str,
    pub ordinal: u64,
    pub node_id: &'a NodeId,
    /// The runs that are handed over.
    pub runs: &'a [&'a Run],
    /// Named when there are no such runs.
    pub from: Option<&'a ProviderInstanceId>,
    pub to: &'a ModelSelection,
}

/// The handoff as the user sees it, before the message it goes with.
#[must_use]
pub fn handoff_item(handoff: &ContextHandoff, shown: &Shown<'_>) -> TurnItem {
    let run_id = &handoff.target_run_id;
    let signal = format!("context-handoff:{}", handoff.id);
    let now = handoff.created_at;
    let mut seen = HashSet::new();
    let mut from: Vec<ProviderInstanceId> = { shown.runs.iter() }
        .map(|run| run.provider_instance_id.clone())
        .filter(|instance| seen.insert(instance.clone()))
        .collect();
    if shown.runs.is_empty() {
        from.extend(shown.from.cloned());
    }
    // As a JavaScript `Map` keeps them: first place, last value.
    let selections: IndexMap<_, _> = { shown.runs.iter() }
        .map(|run| &run.model_selection)
        .map(|selection| {
            (
                (&selection.instance_id, &selection.model),
                selection.clone(),
            )
        })
        .collect();
    TurnItem::Handoff(Box::new(HandoffItem {
        deferred_work: None,
        tool_non_execution_kind: None,
        tool_surface: None,
        tool_icon: None,
        tool_source: None,
        id: derive::run_signal_turn_item(run_id, &signal),
        thread_id: handoff.thread_id.clone(),
        run_id: Some(run_id.clone()),
        node_id: Some(shown.node_id.clone()),
        provider_thread_id: Some(handoff.to_provider_thread_id.clone()),
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: shown.ordinal,
        status: ItemStatus::Completed,
        title: Some(shown.title.to_owned()),
        started_at: Some(now),
        completed_at: Some(now),
        updated_at: now,
        r#type: Default::default(),
        context_handoff_id: handoff.id.clone(),
        from_provider_thread_ids: handoff.from_provider_thread_ids.clone(),
        to_provider_thread_id: handoff.to_provider_thread_id.clone(),
        from_provider_instance_ids: from,
        to_provider_instance_id: shown.to.instance_id.clone(),
        from_model_selections: Some(Some(selections.into_values().collect())),
        to_model: Some(Some(shown.to.model.to_string())),
        strategy: match handoff.strategy {
            Strategy::DeltaSinceTargetLastSeen => ItemStrategy::DeltaSinceTargetLastSeen,
            Strategy::ForkDeltaSummary => ItemStrategy::ForkDeltaSummary,
            Strategy::FullThreadSummary => ItemStrategy::FullThreadSummary,
            Strategy::CheckpointSummary => ItemStrategy::CheckpointSummary,
            Strategy::ManualContext => ItemStrategy::ManualContext,
        },
        summary: Some(Some(handoff.summary_text.clone())),
    }))
}
