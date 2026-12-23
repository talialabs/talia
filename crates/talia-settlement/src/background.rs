//! Compaction in the background (Labs): while a turn works, a copy of its
//! session is compacted once the context nears the agent's own compaction
//! point, and dropped again when the session moves on
//! (`BackgroundCompactionService.ts`). Turn start applies the copy.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use talia_app::Need;
use talia_contracts::{
    OrchestrationV2ProviderTurnStatus as TurnStatus, OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_kernel::{
    Cause, Env, EventFilter, Reactor, Reads, RecordFilter, Sessions, SettingsReader, cause,
};
use talia_model::*;
use talia_provider::{
    BackgroundCompactions, CompactionSource, CompactionStart, DroppedCompaction,
    PreparedCompaction, SessionRuntime,
};
use talia_rules as rules;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::service::lock;

/// How long a stop of the server waits for copies to be removed.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// What the watcher is built from, resolved once every feature has registered.
#[derive(Clone)]
pub struct BackgroundServices {
    pub env: Need<Env>,
    pub reads: Need<dyn Reads>,
    pub sessions: Need<dyn Sessions>,
    pub settings: Need<dyn SettingsReader>,
}

/// Why no copy of a provider thread is tried again in the same attempt.
#[derive(Clone, Copy, PartialEq)]
enum Skip {
    Failed,
    PinnedHead,
    /// Until the input changes, and never on each streaming output delta.
    NoCut {
        input_tokens: u64,
    },
}

#[derive(Default)]
struct Seen {
    /// The prepare under way of each provider thread, with what stops it. One
    /// that is still ending keeps its provider thread to itself.
    preparing: HashMap<ProviderThreadId, CancellationToken>,
    /// Provider threads whose session cannot prepare one, by that session: a
    /// change of that session or another one may add the ability.
    unsupported: HashMap<ProviderThreadId, ProviderSessionId>,
    skipped: HashMap<ProviderThreadId, (RunAttemptId, Skip)>,
    /// Turns that compacted by themselves. Their late usage can still be above
    /// the trigger, and preparing again would pay for a second summary.
    compacted: HashSet<ProviderTurnId>,
    /// Where to ask for the compaction point when the usage leaves it out:
    /// the session and the native thread of a provider thread.
    sessions: HashMap<ProviderThreadId, (ProviderSessionId, String)>,
}

/// One preparation, as the event that asked for it describes it.
struct Work {
    attempt: u64,
    thread_id: ThreadId,
    provider_thread_id: ProviderThreadId,
    run_id: Option<RunId>,
    run_attempt_id: RunAttemptId,
    used_tokens: u64,
    input_tokens: u64,
}

struct Inner {
    services: BackgroundServices,
    /// The copies of this server, which turn start takes from.
    compactions: Arc<BackgroundCompactions>,
    started: AtomicBool,
    seen: Mutex<Seen>,
    stopping: CancellationToken,
    tasks: TaskTracker,
}

/// The background compaction of one server.
#[derive(Clone)]
pub struct BackgroundCompaction(Arc<Inner>);

impl BackgroundCompaction {
    #[must_use]
    pub fn new(services: BackgroundServices, compactions: Arc<BackgroundCompactions>) -> Self {
        Self(Arc::new(Inner {
            services,
            compactions,
            started: AtomicBool::new(false),
            seen: Mutex::default(),
            stopping: CancellationToken::new(),
            tasks: TaskTracker::new(),
        }))
    }

    /// Events from now on are followed, and turning the setting off drops every
    /// copy.
    pub fn start(&self) {
        self.0.started.store(true, Ordering::Release);
        let mut changes = self.0.services.settings.get().changes();
        let service = self.clone();
        self.0.tasks.spawn(async move {
            loop {
                let changed = tokio::select! {
                    () = service.0.stopping.cancelled() => return,
                    changed = changes.next() => changed,
                };
                if changed.is_none() {
                    return;
                }
                if !service.enabled() {
                    service.drop_matching(|_, _| true, "turned off");
                }
            }
        });
    }

    /// Ends every preparation and removes the copies that are ready. A copy
    /// that turn start already took is its own to end.
    pub async fn stop(&self) {
        self.0.stopping.cancel();
        self.drop_matching(|_, _| true, "server stops");
        self.0.tasks.close();
        let clock = self.0.services.env.get().clock.clone();
        let ended = talia_prims::timeout(&*clock, STOP_TIMEOUT, self.0.tasks.wait());
        if ended.await.is_none() {
            tracing::warn!("copies of compacted sessions were not all removed");
        }
    }

    fn enabled(&self) -> bool {
        let settings = self.0.services.settings.get().current();
        settings.background_compaction_enabled
    }

    fn discard(&self, owner: Arc<dyn SessionRuntime>, prepared: PreparedCompaction) {
        // Its own task: a busy agent can take seconds, and it must finish also
        // while the server stops.
        self.0.tasks.spawn(async move {
            owner.discard_prepared_compaction(&prepared).await;
        });
    }

    fn drop_matching(
        &self,
        matches: impl Fn(&CompactionStart, Option<&CompactionSource>) -> bool,
        reason: &str,
    ) {
        for dropped in self.0.compactions.drop_where(matches) {
            let (thread, provider_thread) = dropped.threads();
            tracing::info!(%thread, %provider_thread, reason, "background compaction dropped");
            if let Some(preparing) = lock(&self.0.seen).preparing.get(provider_thread) {
                preparing.cancel();
            }
            if let DroppedCompaction::Ready {
                compaction,
                applying: false,
            } = dropped
            {
                self.discard(compaction.owner, compaction.prepared);
            }
        }
    }

    async fn on_event(&self, event: &EventDraft) {
        let compaction_item = match &event.body {
            EventBody::TurnItemUpdated(item) => match item.as_ref() {
                TurnItem::Compaction(item) => Some(item),
                _ => return,
            },
            _ => None,
        };
        self.drop_matching(
            |start, source| rules::invalidates_background_compaction(start, source, event),
            event.body.kind(),
        );
        if let Some(item) = compaction_item {
            let compacting = matches!(item.status, ItemStatus::Running | ItemStatus::Completed);
            if let (Some(turn), true) = (&item.provider_turn_id, compacting) {
                lock(&self.0.seen).compacted.insert(turn.clone());
            }
            return;
        }
        match &event.body {
            EventBody::ProviderSessionAttached(session)
            | EventBody::ProviderSessionUpdated(session) => self.forget_session(&session.id),
            EventBody::ProviderSessionDetached(detached) => {
                self.forget_session(&detached.provider_session_id);
            }
            EventBody::ProviderThreadUpdated(thread) => {
                let mut seen = lock(&self.0.seen);
                seen.sessions.remove(&thread.id);
                if seen.unsupported.get(&thread.id) != thread.provider_session_id.as_ref() {
                    seen.unsupported.remove(&thread.id);
                }
                let pinned = seen.skipped.get(&thread.id);
                if thread.native_conversation_head_ref.is_none()
                    && pinned.is_some_and(|(_, skip)| *skip == Skip::PinnedHead)
                {
                    seen.skipped.remove(&thread.id);
                }
            }
            EventBody::ProviderTurnUpdated(turn) => self.on_turn(event, turn).await,
            _ => {}
        }
    }

    fn forget_session(&self, id: &ProviderSessionId) {
        let mut seen = lock(&self.0.seen);
        seen.unsupported.retain(|_, session| session != id);
        seen.sessions.retain(|_, (session, _)| session != id);
    }

    /// The usage of a running turn: near enough to the compaction point, a copy
    /// is prepared.
    async fn on_turn(&self, event: &EventDraft, turn: &ProviderTurn) {
        if turn.status != TurnStatus::Running {
            lock(&self.0.seen).compacted.remove(&turn.id);
            return;
        }
        let Some(run_attempt_id) = &turn.run_attempt_id else {
            return;
        };
        let Some(usage) = turn.token_usage.as_ref().and_then(Option::as_ref) else {
            return;
        };
        let provider_thread_id = &turn.provider_thread_id;
        {
            let seen = lock(&self.0.seen);
            if seen.compacted.contains(&turn.id)
                || seen.unsupported.contains_key(provider_thread_id)
            {
                return;
            }
        }
        if self.0.compactions.has(provider_thread_id) || !self.enabled() {
            return;
        }
        // Some agents only send totals: the known output is left out of what a
        // retry is decided by.
        let input_tokens = usage.input_tokens.flatten().unwrap_or_else(|| {
            let output = usage.output_tokens.flatten().unwrap_or(0);
            usage.used_tokens.saturating_sub(output)
        });
        let skipped = lock(&self.0.seen).skipped.get(provider_thread_id).cloned();
        if let Some((attempt, skip)) = skipped
            && attempt == *run_attempt_id
        {
            match skip {
                Skip::Failed | Skip::PinnedHead => return,
                Skip::NoCut { input_tokens: last } if last == input_tokens => return,
                Skip::NoCut { .. } => {}
            }
        }
        let threshold = match usage.auto_compact_threshold.flatten() {
            Some(_) => None,
            None => {
                self.session_threshold(&event.thread_id, provider_thread_id)
                    .await
            }
        };
        if !rules::should_prepare_background_compaction(Some(usage), threshold, 0) {
            return;
        }
        if self.0.stopping.is_cancelled() {
            return;
        }
        let cancelled = self.0.stopping.child_token();
        let attempt = {
            let mut seen = lock(&self.0.seen);
            if seen.preparing.contains_key(provider_thread_id) {
                return;
            }
            let start = CompactionStart {
                app_thread_id: event.thread_id.clone(),
                provider_thread_id: provider_thread_id.clone(),
            };
            let Some(attempt) = self.0.compactions.reserve(start) else {
                return;
            };
            seen.skipped.remove(provider_thread_id);
            seen.preparing
                .insert(provider_thread_id.clone(), cancelled.clone());
            attempt
        };
        let work = Work {
            attempt,
            thread_id: event.thread_id.clone(),
            provider_thread_id: provider_thread_id.clone(),
            run_id: event.run_id.clone(),
            run_attempt_id: run_attempt_id.clone(),
            used_tokens: usage.used_tokens,
            input_tokens,
        };
        let service = self.clone();
        self.0.tasks.spawn(async move {
            // Dropping the preparation makes the session remove what it made.
            let prepared = cancelled.run_until_cancelled(service.prepare(&work)).await;
            if let Some(Err(error)) = prepared {
                tracing::warn!(thread = %work.thread_id, %error, "background compaction skipped");
            }
            // A preparation that stopped before it began leaves nothing.
            let id = &work.provider_thread_id;
            let started = service
                .0
                .compactions
                .drop_where(|start, source| source.is_none() && start.provider_thread_id == *id);
            drop(started);
            lock(&service.0.seen).preparing.remove(id);
        });
    }

    /// Where the session compacts this provider thread by itself, for a token
    /// usage that does not say.
    async fn session_threshold(
        &self,
        thread_id: &ThreadId,
        provider_thread_id: &ProviderThreadId,
    ) -> Option<u64> {
        let cached = lock(&self.0.seen).sessions.get(provider_thread_id).cloned();
        let (session, native) = match cached {
            Some(target) => target,
            None => {
                let thread = self.provider_thread(thread_id, provider_thread_id).await;
                let thread = thread.ok()??;
                let native = thread.native_thread_ref?.native_id?;
                let target = (thread.provider_session_id?, native.to_string());
                lock(&self.0.seen)
                    .sessions
                    .insert(provider_thread_id.clone(), target.clone());
                target
            }
        };
        match self.0.services.sessions.get().get(&session).await {
            Some(runtime) if runtime.prepares_compaction() => {
                runtime.compaction_threshold(&native).await
            }
            _ => {
                lock(&self.0.seen)
                    .unsupported
                    .insert(provider_thread_id.clone(), session);
                None
            }
        }
    }

    async fn provider_thread(
        &self,
        thread_id: &ThreadId,
        provider_thread_id: &ProviderThreadId,
    ) -> Result<Option<ProviderThread>, Cause> {
        let filter = RecordFilter {
            provider_thread_ids: Some(vec![provider_thread_id.clone()]),
            ..RecordFilter::default()
        };
        let reads = self.0.services.reads.get();
        let records = reads.thread_records(thread_id, &[RecordField::ProviderThreads], filter);
        let records = records.await.map_err(cause)?;
        Ok(records
            .provider_threads
            .into_iter()
            .find(|thread| thread.id == *provider_thread_id))
    }

    async fn run_of(&self, work: &Work) -> Result<Option<Run>, Cause> {
        let reads = self.0.services.reads.get();
        let run_id = match &work.run_id {
            Some(id) => id.clone(),
            None => {
                let filter = RecordFilter {
                    attempt_ids: Some(vec![work.run_attempt_id.clone()]),
                    ..RecordFilter::default()
                };
                let records =
                    reads.thread_records(&work.thread_id, &[RecordField::Attempts], filter);
                let records = records.await.map_err(cause)?;
                let mut attempts = records.attempts.into_iter();
                let Some(attempt) = attempts.find(|attempt| attempt.id == work.run_attempt_id)
                else {
                    return Ok(None);
                };
                attempt.run_id
            }
        };
        let filter = RecordFilter {
            run_ids: Some(vec![run_id.clone()]),
            ..RecordFilter::default()
        };
        let records = reads.thread_records(&work.thread_id, &[RecordField::Runs], filter);
        let records = records.await.map_err(cause)?;
        Ok(records.runs.into_iter().find(|run| run.id == run_id))
    }

    async fn prepare(&self, work: &Work) -> Result<(), Cause> {
        // The reservation is there, so turning the setting off from here on
        // drops it; an earlier turn-off found nothing to drop.
        if !self.enabled() {
            return Ok(());
        }
        let id = &work.provider_thread_id;
        let Some(run) = self.run_of(work).await? else {
            return Ok(());
        };
        if run.status != RunStatus::Running
            || run.active_attempt_id.as_ref() != Some(&work.run_attempt_id)
            || run.provider_thread_id.as_ref() != Some(id)
        {
            return Ok(());
        }
        let Some(thread) = self.provider_thread(&work.thread_id, id).await? else {
            return Ok(());
        };
        let native = thread.native_thread_ref.as_ref();
        let native = native.and_then(|native| native.native_id.as_ref());
        let (Some(session_id), Some(native)) = (thread.provider_session_id.clone(), native) else {
            return Ok(());
        };
        let native = native.to_string();
        let session = self.0.services.sessions.get().get(&session_id).await;
        let Some(session) = session.filter(|session| session.prepares_compaction()) else {
            lock(&self.0.seen)
                .unsupported
                .insert(id.clone(), session_id);
            return Ok(());
        };
        let source = CompactionSource {
            app_thread_id: work.thread_id.clone(),
            provider_thread_id: id.clone(),
            provider_session_id: session_id,
            provider_instance_id: run.provider_instance_id.clone(),
            source_native_thread_id: native,
            model_selection: run.model_selection.clone(),
            requires_unpinned_head: session.compaction_requires_unpinned_head(),
            used_tokens_at_cut: work.used_tokens,
        };
        let skip = |why| {
            let attempt = work.run_attempt_id.clone();
            lock(&self.0.seen)
                .skipped
                .insert(id.clone(), (attempt, why));
        };
        if source.requires_unpinned_head && thread.native_conversation_head_ref.is_some() {
            let dropped = self
                .0
                .compactions
                .drop_where(|start, source| source.is_none() && start.provider_thread_id == *id);
            if !dropped.is_empty() {
                skip(Skip::PinnedHead);
            }
            return Ok(());
        }
        if !self.0.compactions.begin(work.attempt, source) {
            return Ok(());
        }
        tracing::info!(thread = %work.thread_id, provider_thread = %id, "background compaction started");
        let prepared = session.prepare_compaction(&thread, &run.model_selection);
        match prepared.await {
            Ok(Some(prepared)) => {
                let copy = prepared.clone();
                let owner = Arc::clone(&session);
                if self.0.compactions.finish(id, work.attempt, copy, owner) {
                    tracing::info!(thread = %work.thread_id, provider_thread = %id, "background compaction ready");
                } else {
                    self.discard(session, prepared);
                }
            }
            failed => {
                let dropped = self.0.compactions.drop_where(|start, source| {
                    source.is_some() && start.provider_thread_id == *id
                });
                if dropped.is_empty() {
                    return Ok(());
                }
                if let Err(error) = failed {
                    skip(Skip::Failed);
                    tracing::warn!(thread = %work.thread_id, %error, "background compaction failed");
                } else {
                    skip(Skip::NoCut {
                        input_tokens: work.input_tokens,
                    });
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl Reactor for BackgroundCompaction {
    fn name(&self) -> &'static str {
        "background-compaction"
    }

    fn filter(&self) -> EventFilter {
        EventFilter::WithTurnItems
    }

    fn wants(&self, event: &StoredEvent) -> bool {
        self.0.started.load(Ordering::Acquire)
            && match &event.event.body {
                EventBody::TurnItemUpdated(item) => {
                    matches!(item.as_ref(), TurnItem::Compaction(_))
                }
                EventBody::RunUpdated(run) => {
                    matches!(run.status, RunStatus::Interrupted | RunStatus::RolledBack)
                }
                EventBody::ProviderTurnUpdated(_)
                | EventBody::ProviderThreadUpdated(_)
                | EventBody::ProviderSessionAttached(_)
                | EventBody::ProviderSessionUpdated(_)
                | EventBody::ProviderSessionDetached(_)
                | EventBody::RunCreated(_)
                | EventBody::ThreadModelSelectionUpdated(_)
                | EventBody::ThreadArchived(_)
                | EventBody::ThreadDeleted(_)
                | EventBody::ThreadProviderSwitched(_) => true,
                _ => false,
            }
    }

    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        self.on_event(&event.event).await;
        Ok(())
    }
}
