//! The threads a sweep looks at, read with upstream's own statements
//! (`ProjectionStore.ts` `getSettlementCandidates` and
//! `getThreadsWithPullRequests`), as `tests/upstream/make-fixtures.mjs` wrote
//! them down.

use std::collections::HashMap;

use talia_contracts::ThreadGuestMessageStatus;
use talia_model::{
    ProviderInstanceId, ProviderThread, PullRequestLink, RunId, RunStatus, Thread, ThreadId,
    Timestamp, TurnItem, TurnItemId,
};
use talia_rules::{BackgroundWork, TurnItemFields, pending_background_work_after};
use talia_store::rusqlite::{Connection, params_from_iter};
use talia_store::{Error, Json};

use crate::links;
use crate::rules::Facts;

const THREADS: &str = include_str!("sql/threads.sql");
const THREAD: &str = include_str!("sql/thread.sql");
const PROVIDER_THREADS: &str = include_str!("sql/provider_threads.sql");
const PENDING_ITEMS: &str = include_str!("sql/pending_items.sql");
const LINKED_THREADS: &str = include_str!("sql/linked_threads.sql");

/// The first word of a message that only asks for compaction; every parameter
/// of the thread statements but the thread's id.
const COMPACT: &str = "/compact";

/// A thread that settlement may look at.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub thread: Thread,
    pub facts: Facts,
    pub quiet: QuietRun,
}

/// Whether the latest run is a scheduled one with nothing for the user to
/// read, as far as the statement can tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuietRun {
    #[default]
    No,
    Yes,
    /// It depends on whether each tool the run called was a reply.
    ByItsTools,
}

/// Every candidate, or the one thread if it is one.
pub fn candidates(conn: &Connection, only: Option<&ThreadId>) -> Result<Vec<Candidate>, Error> {
    let (statement, parameters): (&str, Vec<&str>) = match only {
        None => (THREADS, vec![COMPACT; 5]),
        Some(id) => (
            THREAD,
            vec![COMPACT, COMPACT, COMPACT, id.as_str(), COMPACT, COMPACT],
        ),
    };
    let rows = conn
        .prepare_cached(statement)?
        .query_map(params_from_iter(parameters), |row| {
            Ok(Row {
                thread: row.get::<_, Json<Thread>>("payload_json")?.0,
                latest_run_id: row.get("latest_run_id")?,
                latest_run_status: row.get("latest_run_status")?,
                requested_at: row.get("latest_run_requested_at")?,
                started_at: row.get("latest_run_started_at")?,
                completed_at: row.get("latest_run_completed_at")?,
                quiet_tools: row.get("latest_run_quiet_tools_json")?,
                user_message_at: row.get("latest_user_message_at")?,
                resuming_message_at: row.get("latest_resuming_message_at")?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let ids: Vec<&str> = rows.iter().map(|row| row.thread.id.as_str()).collect();
    let ids = serde_json::to_string(&ids).unwrap_or_default();
    let mut provider_threads: HashMap<String, Vec<ProviderThread>> = HashMap::new();
    let mut statement = conn.prepare_cached(PROVIDER_THREADS)?;
    let mut stored = statement.query([&ids])?;
    while let Some(row) = stored.next()? {
        let thread_id: Option<String> = row.get(0)?;
        let provider_thread = row.get::<_, Json<ProviderThread>>(1)?.0;
        let owner = thread_id.filter(|id| !id.is_empty()).or_else(|| {
            let owner = provider_thread.app_thread_id.as_ref()?;
            Some(owner.as_str().to_owned())
        });
        if let Some(owner) = owner {
            provider_threads
                .entry(owner)
                .or_default()
                .push(provider_thread);
        }
    }

    let mut items: HashMap<String, Vec<TurnItem>> = HashMap::new();
    let mut owners: HashMap<TurnItemId, ProviderInstanceId> = HashMap::new();
    let mut statement = conn.prepare_cached(PENDING_ITEMS)?;
    let mut stored = statement.query([&ids, &ids])?;
    while let Some(row) = stored.next()? {
        let thread_id: String = row.get("thread_id")?;
        let item = row.get::<_, Json<TurnItem>>("payload_json")?.0;
        let owner: Option<String> = row.get("owning_provider_instance_id")?;
        if let Some(owner) = owner.and_then(|id| ProviderInstanceId::try_from(id).ok()) {
            owners.insert(item.id().clone(), owner);
        }
        items.entry(thread_id).or_default().push(item);
    }

    Ok(rows
        .into_iter()
        .map(|row| {
            let id = row.thread.id.to_string();
            let id = id.as_str();
            candidate(
                row,
                provider_threads.get(id).map_or(&[][..], Vec::as_slice),
                items.get(id).map_or(&[][..], Vec::as_slice),
                &owners,
            )
        })
        .collect())
}

/// The ids and links of every thread that has any, archived ones included.
pub fn linked_links(conn: &Connection) -> Result<Vec<PullRequestLink>, Error> {
    let mut statement = conn.prepare_cached(LINKED_THREADS)?;
    let mut rows = statement.query([])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let thread = row.get::<_, Json<Thread>>("payload_json")?.0;
        all.extend(thread.pull_requests.flatten().unwrap_or_default());
    }
    Ok(all)
}

struct Row {
    thread: Thread,
    latest_run_id: Option<String>,
    latest_run_status: Option<String>,
    requested_at: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    quiet_tools: Option<String>,
    user_message_at: Option<String>,
    resuming_message_at: Option<String>,
}

/// `shellStatusFromStoredRunStatus`; a status this build does not know reads as
/// failed.
fn status(stored: &str) -> RunStatus {
    serde_json::from_value(serde_json::Value::from(stored)).unwrap_or(RunStatus::Failed)
}

fn at(text: Option<&String>) -> Option<i64> {
    text.and_then(|text| links::parse_ms(text))
}

fn millis(value: Option<&Option<Timestamp>>) -> Option<i64> {
    value
        .and_then(Option::as_ref)
        .map(|time| time.epoch_millis())
}

fn candidate(
    row: Row,
    provider_threads: &[ProviderThread],
    turn_items: &[TurnItem],
    owners: &HashMap<TurnItemId, ProviderInstanceId>,
) -> Candidate {
    let thread = row.thread;
    let latest_status = row.latest_run_status.as_deref().map(status);
    let links: &[PullRequestLink] = match &thread.pull_requests {
        Some(Some(links)) => links,
        _ => &[],
    };
    let pending = pending_background_work_after(
        latest_status.filter(|_| row.latest_run_id.is_some()),
        &BackgroundWork {
            provider_threads,
            turn_items,
            active_provider_thread_id: thread.active_provider_thread_id.as_ref(),
            has_active_run: Some(false),
            pull_requests: links,
            owning_instances: Some(owners),
            ..BackgroundWork::default()
        },
    );
    let quiet = match row.quiet_tools.as_deref() {
        None => QuietRun::No,
        Some("[]") => QuietRun::Yes,
        Some(_) => QuietRun::ByItsTools,
    };
    let guests = thread.guest_share.as_ref().and_then(Option::as_ref);
    let pending_guest_messages = guests.map_or(0, |share| {
        share
            .messages
            .iter()
            .filter(|message| message.status == ThreadGuestMessageStatus::Pending)
            .count()
    });
    let facts = Facts {
        created_at: thread.created_at.epoch_millis(),
        archived: thread.archived_at.is_some(),
        settled_override: thread.settled_override,
        pinned: thread.pinned_at.as_ref().is_some_and(Option::is_some),
        auto_settle_disabled: thread
            .auto_settle_disabled_at
            .as_ref()
            .is_some_and(Option::is_some),
        snoozed_until: millis(thread.snoozed_until.as_ref()),
        snoozed_at: millis(thread.snoozed_at.as_ref()),
        last_snooze_wake_at: millis(thread.last_snooze_wake_at.as_ref()),
        latest_run_id: row.latest_run_id.and_then(|id| RunId::try_from(id).ok()),
        latest_status,
        latest_run_requested_at: at(row.requested_at.as_ref()),
        latest_run_started_at: at(row.started_at.as_ref()),
        latest_run_completed_at: at(row.completed_at.as_ref()),
        latest_user_message_at: at(row.user_message_at.as_ref()),
        latest_resuming_message_at: at(row.resuming_message_at.as_ref()),
        // The statements leave out threads with an active run or an open request.
        activity_run: false,
        pending_request: None,
        pending_background_tasks: pending,
        pending_guest_messages: pending_guest_messages as u64,
        pull_requests: links.to_vec(),
        linked_pull_request: thread.linked_pull_request.clone().flatten(),
        branch_pull_request: thread.branch_pull_request.clone().flatten(),
    };
    Candidate {
        thread,
        facts,
        quiet,
    }
}
