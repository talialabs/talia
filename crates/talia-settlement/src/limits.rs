//! Threads that a usage limit stopped: which there are, and what is to be done
//! about one (`usageLimitRecovery.ts`, and `ProjectionStore.ts`
//! `getLimitRecoveryCandidates` and `getLimitRecoveryWakeAt`). The statements
//! are upstream's own, as `tests/upstream/make-limit-fixtures.mjs` wrote them
//! down.

use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2AppThreadSettledOverride as Settled,
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CommandMessageDispatchDispatchMode as DispatchMode,
    OrchestrationV2CommandMessageDispatchDispatchModeStartImmediately as StartImmediately,
    OrchestrationV2CommandThreadMetadataUpdate as MetadataUpdate,
    OrchestrationV2CreationSource as CreationSource, OrchestrationV2LimitRecovery as LimitRecovery,
    OrchestrationV2LimitRecoveryUpdate, OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::ImportedWork;
use talia_model::{
    ClientCommand, CommandId, MessageId, RunId, Thread, ThreadId, Timestamp, TurnItem,
};
use talia_store::rusqlite::{Connection, params};
use talia_store::{Error, Json};

const CANDIDATES: &str = include_str!("sql/limit_candidates.sql");
const CANDIDATE: &str = include_str!("sql/limit_candidate.sql");
const WAKE: &str = include_str!("sql/limit_wake.sql");

/// A limit whose reset passed longer ago than this is not armed any more.
const MAX_OVERDUE_ARM_MS: i64 = 24 * 60 * 60 * 1_000;

const CONTINUE: &str = "Continue where you left off.";

/// What the queries are asked with.
#[derive(Clone, Copy, Debug)]
pub struct Asked {
    pub now: Timestamp,
    /// The setting `autoResumeLimitedThreads`.
    pub auto_resume: bool,
    /// The setting `snoozeLimitedThreads`.
    pub snooze: bool,
    /// Also the ones whose reset has not come yet.
    pub include_pending_resumes: bool,
}

/// A thread whose latest run a usage limit stopped (`LimitRecoveryRow`).
#[derive(Clone, Debug)]
pub struct Limited {
    pub thread: Thread,
    pub run_id: RunId,
    /// When to go on: the provider's reset, or the next try of a continuation
    /// that was refused.
    pub reset_at: Option<String>,
    pub run_requested_at: Timestamp,
    pub run_completed_at: Option<Timestamp>,
    /// Set when the run was itself a continuation that was refused.
    pub refused_continuation_of: Option<RunId>,
}

/// What to do about a [`Limited`] thread.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Record that the thread waits for the reset.
    Arm {
        command_id: CommandId,
        run_id: RunId,
        reset_at: String,
        auto_resume: bool,
        snooze: bool,
    },
    /// Send the continuation.
    Resume {
        command_id: CommandId,
        message_id: MessageId,
        run_id: RunId,
        request_id: Option<CommandId>,
    },
}

/// Every thread there is something to do about, or the one thread if so.
pub fn limited(
    conn: &Connection,
    only: Option<&ThreadId>,
    asked: Asked,
) -> Result<Vec<Limited>, Error> {
    let now = asked.now.to_string();
    let flags = (
        i64::from(asked.auto_resume),
        i64::from(asked.snooze),
        i64::from(asked.include_pending_resumes),
    );
    let mut statement = conn.prepare_cached(match only {
        None => CANDIDATES,
        Some(_) => CANDIDATE,
    })?;
    let mut rows = match only {
        None => statement.query(params![now, flags.0, flags.1, flags.2])?,
        Some(id) => statement.query(params![now, flags.0, flags.1, flags.2, id.as_str()])?,
    };
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let thread = row.get::<_, Json<Thread>>("payload_json");
        let item = row.get::<_, Json<TurnItem>>("failure_payload_json");
        let (Json(thread), Json(item)) = match (thread, item) {
            (Ok(thread), Ok(item)) => (thread, item),
            // One that cannot be read must not hide the others' limits.
            (Err(error), _) | (_, Err(error)) => {
                let run: String = row.get("run_id")?;
                tracing::warn!(%run, %error, "a thread at a usage limit cannot be read");
                continue;
            }
        };
        let session_error: Option<String> = row.get("last_error")?;
        let failure = match &item {
            TurnItem::Error(item) => Some(&item.failure),
            _ => None,
        };
        let summary = talia_rules::thread_error_summary(failure, session_error.as_deref());
        if summary.last_error_class != Some(FailureClass::UsageLimit) {
            continue;
        }
        let requested: String = row.get("requested_at")?;
        let completed: Option<String> = row.get("completed_at")?;
        let (Some(run_requested_at), run_completed_at) =
            (time(&requested), completed.as_deref().and_then(time))
        else {
            continue;
        };
        let refusals: i64 = row.get("refusals")?;
        let source: Option<String> = row.get("continuation_of_run_id")?;
        let refused_continuation_of = source
            .filter(|_| refusals > 0)
            .and_then(|id| RunId::try_from(id).ok());
        let reset_at = match refused_continuation_of {
            Some(_) => talia_rules::refused_continuation_retry_at(
                run_completed_at.unwrap_or(run_requested_at),
                usize::try_from(refusals).unwrap_or(0),
            ),
            None => summary.usage_limit_reset_at.map(str::to_owned),
        };
        let Ok(run_id) = RunId::try_from(row.get::<_, String>("run_id")?) else {
            continue;
        };
        found.push(Limited {
            thread,
            run_id,
            reset_at,
            run_requested_at,
            run_completed_at,
            refused_continuation_of,
        });
    }
    Ok(found)
}

/// The next time after `now` at which a thread that waits may be due, in
/// milliseconds (`getLimitRecoveryWakeAt`).
pub fn wake_at(conn: &Connection, now: Timestamp) -> Result<Option<i64>, Error> {
    let mut statement = conn.prepare_cached(WAKE)?;
    let found = statement.query_row(params![now.to_string()], |row| {
        let reset: Option<f64> = row.get(0)?;
        let snooze: Option<f64> = row.get(1)?;
        Ok([reset, snooze]
            .into_iter()
            .flatten()
            .reduce(f64::min)
            .map(|millis| millis.round() as i64))
    })?;
    Ok(found)
}

/// Whether the limited run is one that the server this home was imported from
/// ran too. That server goes on with it by itself, so this one must not.
pub(crate) fn is_the_others(imported: Option<&Arc<dyn ImportedWork>>, limited: &Limited) -> bool {
    imported.is_some_and(|imported| {
        imported.has_thread(&limited.thread.id)
            && imported
                .thread_imported_at(&limited.thread.id)
                .is_none_or(|at| limited.run_requested_at <= at)
    })
}

/// `stopReachedRun`: whether a Stop was stored against the run.
pub(crate) fn stop_reached(turn_items: &[TurnItem], run_id: &RunId) -> bool {
    turn_items.iter().any(|item| {
        matches!(item, TurnItem::RunInterruptRequest(item)
            if item.run_id.as_ref() == Some(run_id)
                && item.status != ItemStatus::Cancelled)
    })
}

fn time(text: &str) -> Option<Timestamp> {
    Timestamp::from_epoch_millis(date_parse(text)?)
}

/// `Date.parse`, on a server that runs in UTC.
fn date_parse(text: &str) -> Option<i64> {
    talia_prims::DateTimeUtc::parse(text).map(|time| time.millis())
}

fn recovery(thread: &Thread) -> Option<&LimitRecovery> {
    thread.limit_recovery.as_ref()?.as_ref()
}

impl Limited {
    /// Whether the thread is recorded as waiting to be continued for this run
    /// and this reset.
    #[must_use]
    pub fn is_armed(&self) -> bool {
        recovery(&self.thread).is_some_and(|recovery| {
            recovery.auto_resume
                && recovery.run_id == self.run_id
                && Some(&recovery.reset_at) == self.reset_at.as_ref()
        })
    }

    /// `limitRecoveryCommand`: what is to be done at `now_ms`, under the two
    /// settings.
    #[must_use]
    pub fn step(&self, auto_resume: bool, now_ms: i64, snooze: bool) -> Option<Step> {
        let thread = &self.thread;
        let reset_at = self.reset_at.as_ref().filter(|reset| !reset.is_empty())?;
        if thread.archived_at.is_some() || thread.settled_override == Some(Settled::Settled) {
            return None;
        }
        let reset_ms = date_parse(reset_at)?;
        let ran = self.run_completed_at.unwrap_or(self.run_requested_at);
        if reset_ms <= ran.epoch_millis() {
            return None;
        }
        let recovery = recovery(thread);
        let identity = format!("{}:{}:{reset_ms}", thread.id, self.run_id);
        let armed = recovery
            .filter(|recovery| recovery.run_id == self.run_id && recovery.reset_at == *reset_at);
        let Some(armed) = armed else {
            if now_ms - reset_ms > MAX_OVERDUE_ARM_MS {
                return None;
            }
            let carried = recovery.is_some_and(|recovery| {
                recovery.auto_resume
                    && Some(&recovery.run_id) == self.refused_continuation_of.as_ref()
            });
            let resumes = auto_resume || carried;
            if !resumes && (!snooze || reset_ms <= now_ms) {
                return None;
            }
            return Some(Step::Arm {
                command_id: CommandId::try_from(format!("limit-arm:{identity}")).ok()?,
                run_id: self.run_id.clone(),
                reset_at: reset_at.clone(),
                auto_resume: resumes,
                snooze: snooze && reset_ms > now_ms,
            });
        };
        if !armed.auto_resume || reset_ms > now_ms {
            return None;
        }
        let snoozed = thread.snoozed_until.flatten();
        if snoozed.is_some_and(|until| until.epoch_millis() > now_ms) {
            return None;
        }
        let request_id = armed.request_id.clone().flatten();
        let asked = request_id.as_ref().map_or("legacy", CommandId::as_str);
        let delivery = format!("limit-resume:{identity}:{asked}");
        Some(Step::Resume {
            command_id: CommandId::try_from(delivery.clone()).ok()?,
            message_id: MessageId::try_from(delivery).ok()?,
            run_id: self.run_id.clone(),
            request_id,
        })
    }
}

impl Step {
    /// The command this step is.
    #[must_use]
    pub fn command(&self, thread_id: &ThreadId) -> ClientCommand {
        match self {
            Self::Arm {
                command_id,
                run_id,
                reset_at,
                auto_resume,
                snooze,
            } => ClientCommand::ThreadMetadataUpdate(Box::new(arm_command(
                command_id.clone(),
                thread_id.clone(),
                OrchestrationV2LimitRecoveryUpdate {
                    run_id: run_id.clone(),
                    reset_at: reset_at.clone(),
                    auto_resume: Some(Some(*auto_resume)),
                    snooze: Some(Some(*snooze)),
                },
            ))),
            Self::Resume {
                command_id,
                message_id,
                run_id,
                request_id,
            } => ClientCommand::MessageDispatch(Box::new(MessageCommand {
                r#type: Default::default(),
                notification: None,
                guest_message_id: None,
                created_by: Actor::Agent,
                creation_source: CreationSource::Server,
                scheduled_task_id: None,
                sender_thread_id: None,
                linked_sender: None,
                idle_compaction: None,
                retry_of_run_id: None,
                fresh_context: None,
                output_schema: None,
                command_id: command_id.clone(),
                thread_id: thread_id.clone(),
                message_id: message_id.clone(),
                text: CONTINUE.to_owned(),
                context: None,
                attachments: Vec::new(),
                title_seed: None,
                model_selection: None,
                source_plan_ref: None,
                restart_continuation_of_run_id: None,
                usage_limit_continuation_of_run_id: Some(Some(run_id.clone())),
                manual_continuation_of_run_id: None,
                steer_follow_up_of_run_id: None,
                steer_follow_up_after_run_ordinal: None,
                usage_limit_recovery_request_id: request_id.clone().map(Some),
                delivery_intent: None,
                explicit_queue: None,
                delegated_completion: None,
                dispatch_mode: DispatchMode::StartImmediately(StartImmediately {
                    r#type: Default::default(),
                }),
            })),
        }
    }
}

/// `thread.metadata.update` that changes nothing but the thread's recovery.
pub(crate) fn arm_command(
    command_id: CommandId,
    thread_id: ThreadId,
    limit_recovery: OrchestrationV2LimitRecoveryUpdate,
) -> MetadataUpdate {
    MetadataUpdate {
        r#type: Default::default(),
        command_id,
        thread_id,
        title: None,
        regenerate_title: None,
        branch: None,
        worktree_path: None,
        expected_worktree_path: None,
        expected_branch: None,
        continuation: None,
        expected_empty: None,
        limit_recovery: Some(Some(limit_recovery)),
        linked_pull_request: None,
    }
}
