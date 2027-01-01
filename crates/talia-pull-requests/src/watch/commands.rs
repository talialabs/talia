//! The commands that start, stop and record watches
//! (`dispatchThreadMutation` and `dispatchPullRequestWatchSync`,
//! `Orchestrator.ts`).

use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CommandThreadPullRequestWatch as WatchCommand,
    OrchestrationV2CreationSource as CreationSource,
    OrchestrationV2NotificationSourceMonitorPullRequest as Stamp,
    OrchestrationV2ThreadHandoff as Handoff, PullRequestState, PullRequestWatchUntil,
    ThreadPullRequestLinkSource as Source, ThreadPullRequestWatch as Watch,
    ThreadPullRequestWatchAwaitingBaseline as Baseline,
};
use talia_fold::{PullRequestKey, pull_request_key, pull_request_links};
use talia_kernel::{Decide, DispatchError, RecordFilter, cause};
use talia_model::{
    ClientCommand, Command, EventBody, EventDraft, PullRequestLink, RecordField, Thread, Timestamp,
    WatchReading, WatchWake,
};
use talia_prims::DateTimeUtc;

use super::rules::MISSING_TOLD;
use crate::links::{end_watch, fresh, key_of};

/// A field that is there and neither `undefined` nor `null`.
fn set<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}

fn visible(link: &PullRequestLink, key: &PullRequestKey) -> bool {
    link.source != Source::StackDismissed && key_of(link) == *key
}

fn provider_native_subagent(thread: &Thread) -> bool {
    thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        && thread.creation_source == CreationSource::Provider
}

fn settled(thread: &Thread) -> bool {
    thread
        .settled_override
        .as_ref()
        .is_some_and(|o| serde_json::to_value(o).is_ok_and(|value| value == "settled"))
        || thread.settled_at.is_some()
}

fn until_is_merged(watch: &Watch) -> bool {
    set(&watch.until).is_some()
}

/// Only the agent sets `until`; `"merged"` is stored and `"checks"` left out.
fn with_until(mut watch: Watch, until: Option<&PullRequestWatchUntil>) -> Watch {
    let Some(until) = until else {
        return watch;
    };
    let merged = serde_json::to_value(until).is_ok_and(|value| value == "merged");
    if merged != until_is_merged(&watch) {
        watch.until = merged.then(|| Some(Default::default()));
    }
    watch
}

/// The watch a first `watch_pull_request` starts, which keeps what an ended one
/// had told.
fn started(link: &PullRequestLink, wanted: &WatchCommand, now: Timestamp) -> Watch {
    let at = now.to_string();
    let ended = set(&link.ended_watch);
    let pending = match wanted.checks_pending.flatten() {
        Some(pending) => pending,
        None => {
            let synced = link.snapshot.as_ref().is_some_and(|snapshot| {
                serde_json::to_value(snapshot.checks_state).is_ok_and(|s| s == "pending")
            });
            synced || ended.is_some_and(|ended| ended.checks_pending.flatten() == Some(true))
        }
    };
    Watch {
        started_at: at.clone(),
        head_sha: ended.and_then(|w| w.head_sha.clone()),
        failed_checks: ended.map(|w| w.failed_checks.clone()).unwrap_or_default(),
        passed: ended.is_some_and(|w| w.passed),
        passed_checks: ended.map(|w| w.passed_checks.clone()).unwrap_or_default(),
        owed_checks: ended.and_then(|w| w.owed_checks.clone()),
        awaiting_approval: ended.and_then(|w| w.awaiting_approval.clone()),
        approval_announced: ended.and_then(|w| w.approval_announced),
        remarks_through: at,
        remark_ids: Vec::new(),
        conflicting: ended.is_some_and(|w| w.conflicting),
        rebase_required: ended.and_then(|w| w.rebase_required),
        merge_queue_removal_id: None,
        wakes: 0,
        awaiting_baseline: match ended {
            Some(ended) => ended.awaiting_baseline,
            None => Some(Some(Baseline::All)),
        },
        // Who watches again is told again of a required check that never comes.
        checks_awaited_since: ended
            .and_then(|w| w.checks_awaited_since.clone())
            .filter(|since| since.as_deref() != Some(MISSING_TOLD)),
        checks_pending: pending.then_some(Some(true)),
        pushed_at: None,
        until: None,
        stopped_at: None,
    }
}

/// `thread.pull-request.watch`: the thread from now on, or `None` when nothing
/// changes.
pub(crate) fn watch(thread: &Thread, wanted: &WatchCommand, now: Timestamp) -> Option<Thread> {
    let key = pull_request_key(&wanted.host, &wanted.repository, wanted.number, None);
    let mut links = pull_request_links(thread);
    let current = links.iter().position(|link| visible(link, &key));
    // The sender saw this link with another ended watch, or none: a stop came
    // after it looked.
    if wanted.watching
        && let Some(expected) = &wanted.expected_ended_watch
        && let Some(at) = current
        && set(&links[at].watch).is_none()
        && set(&links[at].ended_watch).map(|w| w.started_at.as_str()) != expected.as_deref()
    {
        return None;
    }
    let mut linked = false;
    if wanted.watching
        && current.is_none()
        && let Some(link) = set(&wanted.link)
    {
        let dismissed = links.iter().find(|link| key_of(link) == key).cloned();
        links.retain(|link| key_of(link) != key);
        let mut new = fresh(&key, link.url.clone(), link.source, now).ok()?;
        new.repository_web_url = set(&link.repository_web_url)
            .map(|url| Some(url.clone()))
            .or_else(|| dismissed.as_ref()?.repository_web_url.clone());
        new.ended_watch = dismissed
            .and_then(|d| d.ended_watch)
            .filter(Option::is_some);
        links.push(new);
        linked = true;
    }
    let at = links.iter().position(|link| visible(link, &key))?;
    let before = set(&links[at].watch).cloned();
    let after = if !wanted.watching {
        None
    } else {
        let watch = before
            .clone()
            .unwrap_or_else(|| started(&links[at], wanted, now));
        Some(with_until(watch, set(&wanted.until)))
    };
    if after == before && !linked {
        return None;
    }
    apply(&mut links[at], after);
    let mut next = thread.clone();
    next.pull_requests = Some(Some(links));
    next.updated_at = now;
    Some(next)
}

/// `withPullRequestWatch`.
fn apply(link: &mut PullRequestLink, watch: Option<Watch>) {
    match watch {
        Some(watch) => {
            link.watch = Some(Some(watch));
            link.ended_watch = None;
        }
        None => end_watch(link),
    }
}

/// What one read says of one watch (`syncedPullRequestWatch`).
fn record(thread: &Thread, reading: &WatchReading) -> Option<Thread> {
    let key = pull_request_key(&reading.host, &reading.repository, reading.number, None);
    let mut links = pull_request_links(thread);
    let at = links.iter().position(|link| visible(link, &key))?;
    let existing = set(&links[at].watch);
    if existing.is_none_or(|w| w.started_at != reading.started_at) {
        return None;
    }
    let after = reading.watch.clone().map(|read| {
        // A read in flight keeps what the agent asked to be told about.
        let until = if existing.is_some_and(until_is_merged) {
            "merged"
        } else {
            "checks"
        };
        let until = serde_json::from_value::<PullRequestWatchUntil>(json!(until)).ok();
        let mut watch = with_until(read, until.as_ref());
        // A push cleared the answer while this read was in flight, so its
        // answer is the old head's.
        let cleared = existing.is_none_or(|w| w.checks_pending.is_none());
        if reading.checks_pending_before.is_some() && cleared {
            watch.checks_pending = None;
        }
        watch
    });
    if after.is_none()
        && let Some(ended) = &reading.ended_watch
    {
        links[at].watch = Some(Some(ended.clone()));
    }
    apply(&mut links[at], after);
    let mut next = thread.clone();
    next.pull_requests = Some(Some(links));
    Some(next)
}

/// `thread.pull-request-watch.checks-reopen`.
pub(crate) fn reopen(thread: &Thread, after_push: bool, now: Timestamp) -> Option<Thread> {
    let mut links = pull_request_links(thread);
    let mut changed = false;
    for link in &mut links {
        let Some(Some(watch)) = &mut link.watch else {
            continue;
        };
        if !after_push && watch.checks_pending.is_none() {
            continue;
        }
        changed = true;
        watch.checks_pending = None;
        if after_push {
            watch.pushed_at = Some(Some(now.to_string()));
        }
    }
    let mut next = thread.clone();
    next.pull_requests = Some(Some(links));
    changed.then_some(next)
}

/// Whether the snapshot already says what would end this watch
/// (`pullRequestSnapshotEndsWatch`).
fn snapshot_ends_watch(link: &PullRequestLink, started_at: &str) -> bool {
    let millis = |text: &str| DateTimeUtc::parse(text).map(DateTimeUtc::millis);
    let Some(snapshot) = &link.snapshot else {
        return false;
    };
    match snapshot.state {
        PullRequestState::Merged => true,
        // A restarted watch can see a closed snapshot from before the pull
        // request reopened.
        PullRequestState::Closed => millis(&snapshot.synced_at)
            .zip(millis(started_at))
            .is_some_and(|(synced, started)| synced >= started),
        PullRequestState::Open => false,
    }
}

const MOVED_ON: &str = "The pull request watch ended, its thread settled or a push replaced its head while it was read.";

/// The refusals of a watch start, which a stop never meets.
async fn may_watch(
    cx: &Decide<'_>,
    command: &Command,
    wanted: &WatchCommand,
    thread: &Thread,
) -> Result<(), DispatchError> {
    let id = &thread.id;
    let refuse = |why: String| cx.fail(command, cause(why));
    if provider_native_subagent(thread) {
        return Err(DispatchError::SubagentReadOnly {
            command_id: command.command_id().clone(),
            thread_id: id.clone(),
        });
    }
    if settled(thread) || thread.archived_at.is_some() {
        return Err(refuse(format!(
            "Thread {id} is settled or archived and cannot watch pull requests."
        )));
    }
    // Child tasks report to their parent, which owns the watching.
    if thread.lineage.relationship_to_parent == Some(Relationship::Subagent) {
        return Err(refuse(format!(
            "Thread {id} is a subagent; its parent thread watches pull requests."
        )));
    }
    // An agent's call can race a Stop; a user can still watch.
    if set(&wanted.link).is_some_and(|link| link.source == Source::Agent) {
        let filter = RecordFilter {
            include_latest_executed_run: true,
            run_statuses: Some(Vec::new()),
            ..Default::default()
        };
        let records = cx.records(id, &[RecordField::Runs], filter).await?;
        let Some(run) = talia_rules::latest_executed_run(&records.runs) else {
            return Ok(());
        };
        let filter = RecordFilter {
            turn_item_types: Some(vec!["run_interrupt_request"]),
            turn_item_run_id: Some(run.id.clone()),
            ..Default::default()
        };
        let marks = cx.records(id, &[RecordField::TurnItems], filter).await?;
        let stopped = marks.turn_items.iter().any(|item| {
            matches!(item, talia_model::TurnItem::RunInterruptRequest(mark)
                if mark.status != talia_contracts::OrchestrationV2TurnItemStatus::Cancelled
                    && mark.run_id.as_ref() == Some(&run.id))
        });
        if stopped {
            return Err(refuse(format!("Thread {id} was stopped.")));
        }
    }
    Ok(())
}

/// Decides `thread.pull-request.watch` for a thread that is not deleted.
pub(crate) async fn decide_watch(
    cx: &mut Decide<'_>,
    command: &Command,
    wanted: &WatchCommand,
    thread: &Thread,
) -> Result<(), DispatchError> {
    if wanted.watching {
        may_watch(cx, command, wanted, thread).await?;
    }
    let now = cx.now();
    if let Some(next) = watch(thread, wanted, now) {
        synced(cx, next, now);
    }
    Ok(())
}

pub(crate) fn synced(cx: &mut Decide<'_>, thread: Thread, now: Timestamp) {
    let id = thread.id.clone();
    let instance = thread.provider_instance_id.clone();
    let body = EventBody::ThreadPullRequestSynced(Box::new(thread));
    cx.emit(EventDraft::new(id, now, body).instance(instance));
}

/// Decides `thread.pull-request-watch.sync`: what was read is recorded, and the
/// thread is told the news, unless the watches moved on meanwhile.
pub(crate) async fn decide_sync(
    cx: &mut Decide<'_>,
    command: &Command,
    primary: &WatchReading,
    others: &[WatchReading],
    wake: Option<&WatchWake>,
    thread: &Thread,
) -> Result<(), DispatchError> {
    let readings: Vec<&WatchReading> = std::iter::once(primary).chain(others).collect();
    let links = pull_request_links(thread);
    let found = |reading: &WatchReading| {
        let key = pull_request_key(&reading.host, &reading.repository, reading.number, None);
        links.iter().find(|link| visible(link, &key))
    };
    let inactive = thread.archived_at.is_some()
        || settled(thread)
        || matches!(
            set(&thread.handoff),
            Some(Handoff::Variant1(_) | Handoff::Variant2(_))
        )
        || provider_native_subagent(thread);
    // An idle thread dispatches immediately, past the queued-wake checks.
    let outdated: Vec<bool> = readings
        .iter()
        .map(|reading| {
            wake.is_some()
                && reading.watch.is_some()
                && found(reading).is_some_and(|link| snapshot_ends_watch(link, &reading.started_at))
        })
        .collect();
    // A push or rerun during the read makes its news on checks and conflicts
    // the replaced head's. The read after the push reports it instead.
    let raced = readings.iter().any(|reading| {
        reading.watch.is_some()
            && !reading.includes_remarks
            && reading.checks_pending_before.is_some()
            && found(reading)
                .and_then(|link| set(&link.watch))
                .is_none_or(|watch| watch.checks_pending.is_none())
    });
    let moved_on = readings.iter().any(|reading| {
        let Some(watch) = found(reading).and_then(|link| set(&link.watch)) else {
            return true;
        };
        watch.started_at != reading.started_at
            || (reading.watch.is_some()
                && reading.pushed_at_before.as_deref() != set(&watch.pushed_at).map(String::as_str))
    });
    if moved_on
        || (wake.is_some() && (inactive || raced))
        // One wake cannot drop the news of just some of its pull requests; the
        // sender splits it.
        || (readings.len() > 1 && outdated.contains(&true))
    {
        return Err(cx.fail(command, cause(MOVED_ON)));
    }
    let now = cx.now();
    let mut thread = thread.clone();
    for reading in &readings {
        let Some(next) = record(&thread, reading) else {
            continue;
        };
        thread = next;
        let key = pull_request_key(&reading.host, &reading.repository, reading.number, None);
        let link = pull_request_links(&thread)
            .into_iter()
            .find(|link| key_of(link) == key);
        if let Some(link) = link {
            let body = EventBody::ThreadPullRequestLinkUpdated(Box::new(link));
            cx.emit(
                EventDraft::new(thread.id.clone(), now, body)
                    .instance(thread.provider_instance_id.clone()),
            );
        }
    }
    let Some(wake) = wake else {
        return Ok(());
    };
    if outdated.first() == Some(&true) {
        return Ok(());
    }
    let message =
        wake_message(command, wake, &readings).map_err(|error| cx.fail(command, cause(error)))?;
    cx.nested(&message).await
}

/// The message a wake is, stamped with the watches it speaks of.
fn wake_message(
    command: &Command,
    wake: &WatchWake,
    readings: &[&WatchReading],
) -> Result<Command, String> {
    let shown = |error: &dyn std::fmt::Display| error.to_string();
    let mut stamps: Vec<Value> = Vec::new();
    for (at, reading) in readings.iter().enumerate() {
        let key = pull_request_key(&reading.host, &reading.repository, reading.number, None);
        let head = if reading.includes_remarks {
            Value::Null
        } else {
            json!(reading.watch.as_ref().and_then(|w| w.head_sha.as_ref()))
        };
        let mut stamp = json!({
            "host": key.host,
            "repository": key.repository,
            "number": key.number,
            "watchStartedAt": reading.started_at,
            "headSha": head,
        });
        if reading.watch.is_none() {
            stamp["watchEnded"] = json!(true);
        }
        if readings.len() > 1
            && let Some(section) = wake.sections.get(at)
        {
            stamp["section"] = serde_json::to_value(section).map_err(|e| shown(&e))?;
        }
        // Read back so a stamp that cannot be stored is refused here.
        serde_json::from_value::<Stamp>(stamp.clone()).map_err(|e| shown(&e))?;
        stamps.push(stamp);
    }
    let mut source = json!({ "kind": "monitor" });
    let mut stamps = stamps.into_iter();
    source["pullRequest"] = stamps.next().unwrap_or_default();
    let others: Vec<Value> = stamps.collect();
    if !others.is_empty() {
        source["otherPullRequests"] = json!(others);
    }
    let mut notification = serde_json::to_value(&wake.notification).map_err(|e| shown(&e))?;
    notification["source"] = source;
    let message = json!({
        "type": "message.dispatch",
        "commandId": command.command_id(),
        "threadId": command.thread_id(),
        "messageId": wake.message_id,
        "text": wake.text,
        "notification": notification,
        "attachments": [],
        "dispatchMode": { "type": "queue_after_active" },
        "createdBy": "agent",
        "creationSource": "server",
    });
    serde_json::from_value::<ClientCommand>(message)
        .map(Command::from)
        .map_err(|e| shown(&e))
}
