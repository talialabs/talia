//! When an idle Claude thread should compact (`IdleCompaction.ts`).

use talia_contracts::{
    OrchestrationV2AppThreadSettledOverride as SettledOverride,
    OrchestrationV2ContextTransferStatus as TransferStatus,
    OrchestrationV2ContextTransferType as TransferType,
    OrchestrationV2ProviderTurnTokenUsage as TokenUsage, OrchestrationV2RuntimeRequestStatus,
    OrchestrationV2TurnItemSubagentOrigin as SubagentOrigin,
};
use talia_model::{Run, RunId, RunStatus, ThreadRecords, TurnItem};
use talia_prims::js;

use crate::background::{BackgroundWork, pending_work_among};
use crate::sessions::is_listed_thread_lineage;
use crate::usage::date_parse;

/// Claude Code's idle compaction defaults to 200K. Below that a cold re-read is
/// cheap, so compacting mostly loses context for little saving.
const MIN_CONTEXT_TOKENS: u64 = 200_000;
/// Start this long before the cache expires: enough for the session to resume
/// and send the compaction while the cache is still warm.
const LEAD_MS: i64 = 2 * 60_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdleCompactionWindow<'a> {
    pub run_id: &'a RunId,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// The window ends when the prompt cache of Claude's last request expires;
/// compacting after that pays a full uncached read
/// (`idleCompactionWindow`). Needs `runs`, `messages`, `provider_threads`,
/// `provider_turns`, `runtime_requests`, `turn_items` and `context_transfers`.
#[must_use]
pub fn idle_compaction_window(
    records: &ThreadRecords,
    now_ms: i64,
) -> Option<IdleCompactionWindow<'_>> {
    let thread = &records.thread;
    if thread.deleted_at.is_some()
        || thread.archived_at.is_some()
        || thread.settled_at.is_some()
        || thread.settled_override == Some(SettledOverride::Settled)
        || thread
            .snoozed_until
            .flatten()
            .is_some_and(|until| until.epoch_millis() > now_ms)
        || !is_listed_thread_lineage(&thread.lineage)
    {
        return None;
    }
    // A removed or steered queued message leaves a cancelled run that never
    // started.
    let mut latest: Option<&Run> = None;
    for run in &records.runs {
        if (run.status != RunStatus::Cancelled || run.started_at.is_some())
            && latest.is_none_or(|latest| run.ordinal > latest.ordinal)
        {
            latest = Some(run);
        }
    }
    let latest =
        latest.filter(|run| run.status == RunStatus::Completed && run.completed_at.is_some())?;
    let message = records
        .messages
        .iter()
        .find(|message| message.id == latest.user_message_id)?;
    // Never compact a compaction, so one idle spell compacts at most once.
    if js::to_lower_case(js::trim(&message.text)) == "/compact" {
        return None;
    }
    let waiting = records
        .runtime_requests
        .iter()
        .any(|request| request.status == OrchestrationV2RuntimeRequestStatus::Pending)
        // A pending merge-back belongs to the user's next message.
        || records.context_transfers.iter().any(|transfer| {
            transfer.r#type == TransferType::MergeBack
                && transfer.target_thread_id == thread.id
                && transfer.status == TransferStatus::Pending
        });
    if waiting {
        return None;
    }
    // Background work reports into the next turn; compaction would swallow it.
    // A delegated child's result arrives later as its own message.
    let work = BackgroundWork {
        latest_run: Some(latest),
        runs: Some(&records.runs),
        provider_threads: &records.provider_threads,
        active_provider_thread_id: thread.active_provider_thread_id.as_ref(),
        ..BackgroundWork::default()
    };
    let items = records.turn_items.iter().filter(
        |item| !matches!(item, TurnItem::Subagent(item) if item.origin == SubagentOrigin::AppOwned),
    );
    if !pending_work_among(&work, items).is_empty() {
        return None;
    }
    let provider_thread = records
        .provider_threads
        .iter()
        .find(|candidate| Some(&candidate.id) == thread.active_provider_thread_id.as_ref())?;
    // The thread's current selection receives the /compact, so it must still be
    // this Claude session. The prompt cache is per model.
    if provider_thread.driver.as_str() != "claudeAgent"
        || Some(&provider_thread.id) != latest.provider_thread_id.as_ref()
        || provider_thread.provider_instance_id != thread.provider_instance_id
        || latest.provider_instance_id != thread.provider_instance_id
        || latest.model_selection.model != thread.model_selection.model
    {
        return None;
    }
    let mut usage: Option<(&TokenUsage, i64)> = None;
    for turn in &records.provider_turns {
        if turn.provider_thread_id != provider_thread.id {
            continue;
        }
        let Some(Some(found)) = &turn.token_usage else {
            continue;
        };
        let at = date_parse(&found.updated_at).unwrap_or(i64::MIN);
        if usage.is_none_or(|(_, latest)| at > latest) {
            usage = Some((found, at));
        }
    }
    let (usage, _) = usage.filter(|(usage, _)| usage.used_tokens >= MIN_CONTEXT_TOKENS)?;
    // A request served fully from cache creates no cache entry and reports no
    // TTL, but it still refreshes the cache. Treat it as unknown and skip.
    let end_ms = date_parse(usage.prompt_cache_expires_at.as_ref()?.as_ref()?)?;
    (now_ms < end_ms).then_some(IdleCompactionWindow {
        run_id: &latest.id,
        start_ms: end_ms - LEAD_MS,
        end_ms,
    })
}
