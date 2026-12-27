//! Follows the events of one turn until nothing of it is at work any more
//! (`RunExecutionService.ts:1345-2600`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use talia_contracts::ResponseStreamingMode;
use talia_kernel::{Cause, Guard, TurnHold, Write, cause};
use talia_model::*;
use talia_prims::timeout;
use talia_provider::{
    AdapterError, AdapterEvent, AdapterEvents, Disposition, InterruptTurn, TerminalStatus,
};
use talia_rules::is_storage_unavailable;
use tokio_util::sync::CancellationToken;

use crate::finish::Finish;
use crate::ingest::{While, end_of};
use crate::items::{Active, End, ItemFields, is_ended_turn};
use crate::job::{FIRST_RETRY, Fault, Job, LONGEST_RETRY, server_failure};
use crate::routing::Routing;
use crate::streaming::{Filtered, Streaming};
use crate::work::{OpenWork, Tracker, end_children, ended_item};

/// An agent that no longer answers must not keep its failed run open. Upstream
/// waits without a limit.
const INTERRUPT_LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
#[error("Provider event stream ended without a root terminal.")]
struct EndedEarly;

/// Why following the events ended without an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Followed {
    /// The run is finished and nothing it started is at work.
    Settled,
    Cancelled,
    Stopping,
}

/// The agent's report that the turn is over.
#[derive(Clone)]
struct Terminal {
    status: TerminalStatus,
    disposition: Disposition,
    prompt_dropped: bool,
}

impl Terminal {
    fn of(event: &AdapterEvent) -> Option<Self> {
        let AdapterEvent::TurnTerminal {
            status,
            disposition,
            prompt_dropped,
            ..
        } = event
        else {
            return None;
        };
        Some(Self {
            status: status.clone(),
            disposition: *disposition,
            prompt_dropped: *prompt_dropped,
        })
    }

    /// How the children end with the turn; `None` when they go on.
    fn children_end(&self) -> Option<End> {
        match &self.status {
            TerminalStatus::Completed { .. } => None,
            TerminalStatus::Failed(failure) if failure.child_turns_continue => None,
            status => Some(end_of(status)),
        }
    }

    fn reason(&self) -> Option<String> {
        match &self.status {
            TerminalStatus::Completed { reason }
            | TerminalStatus::Interrupted { reason }
            | TerminalStatus::Cancelled { reason } => reason.clone(),
            TerminalStatus::Failed(_) => None,
        }
    }
}

pub(crate) struct Turn {
    job: Arc<Job>,
    /// Dropped with the end of the run; what still runs in the background
    /// keeps the session by itself.
    hold: Option<TurnHold>,
    routing: Routing,
    tracker: Tracker,
    streaming: Streaming,
    terminal: Option<Terminal>,
    /// The latest snapshot of the turn itself.
    root_turn: Option<ProviderTurn>,
    latest_item_ordinal: u64,
    /// The last events are stored, or the run was not ours to end any more.
    pub finalized: bool,
    /// A later run took over the native thread.
    owner_lost: bool,
    /// The native thread's last snapshot says that work is pending.
    pending_work: bool,
    ownership_checked: bool,
    /// Held text writes nothing, so its item would get its place only when it
    /// is written, behind every item that began after it.
    reserved: HashSet<TurnItemId>,
    /// The end of the run settled its items; held text must not reopen them.
    flush_closed: bool,
    /// A write was held up, so what comes after it can be out of date.
    delayed: bool,
}

/// Rows of tracked work that the store still has as open.
#[derive(Default)]
struct Unsettled {
    subagents: IndexMap<NodeId, Subagent>,
    nodes: IndexMap<NodeId, Node>,
    items: IndexMap<TurnItemId, TurnItem>,
}

impl Turn {
    pub fn new(
        job: Arc<Job>,
        mode: ResponseStreamingMode,
        related: (&[ThreadId], &[ProviderThreadId]),
        inherited: HashMap<TurnItemId, RunId>,
        hold: TurnHold,
    ) -> Self {
        let run = &job.records.run;
        let tracker = Tracker::new(&run.thread_id, &run.id, &inherited);
        let attempt = &job.records.attempt;
        let routing = Routing::new(attempt, &run.thread_id, related.0, related.1, inherited);
        Self {
            hold: Some(hold),
            routing,
            tracker,
            streaming: Streaming::new(mode),
            terminal: None,
            root_turn: None,
            latest_item_ordinal: job.first_item_ordinal,
            finalized: false,
            owner_lost: false,
            pending_work: false,
            ownership_checked: false,
            reserved: HashSet::new(),
            flush_closed: false,
            delayed: false,
            job,
        }
    }

    fn now_ms(&self) -> i64 {
        self.job.services.env().clock.now_millis()
    }

    /// Whether the agent said anything about the turn yet.
    pub fn has_begun(&self) -> bool {
        self.root_turn.is_some()
    }

    /// Waits for the first word of a turn whose run was stopped while the agent
    /// was asked to begin it. False when it never comes: the session ended, or
    /// took a later turn. Meanwhile the session is not kept for this run.
    pub async fn begins_late(&mut self, events: &mut AdapterEvents) -> Result<bool, Cause> {
        self.hold = None;
        let job = Arc::clone(&self.job);
        loop {
            let event = tokio::select! {
                biased;
                () = job.services.stopping.cancelled() => return Ok(false),
                event = events.recv() => event,
            };
            let Some(Ok(event)) = event else {
                return Ok(false);
            };
            if self.own_turn(&event).is_some() {
                self.take(event).await?;
                return Ok(true);
            }
            // What else comes is of other runs, which follow it themselves.
            if let AdapterEvent::TurnUpdated { turn, .. } = &event
                && turn.provider_thread_id == job.origin.provider_thread
                && turn.ordinal * 100 >= job.first_item_ordinal
                && !is_ended_turn(turn.status)
            {
                return Ok(false);
            }
        }
    }

    /// Stores events until the turn and its background work are over.
    pub async fn follow(
        &mut self,
        events: &mut AdapterEvents,
        cancel: &CancellationToken,
    ) -> Result<Followed, Cause> {
        let job = Arc::clone(&self.job);
        let clock = &job.services.env().clock;
        loop {
            let due = self.streaming.next_flush_at();
            let due = due.filter(|_| !self.flush_closed);
            let flush = async {
                let Some(at) = due else {
                    return std::future::pending().await;
                };
                let wait = u64::try_from(at - clock.now_millis()).unwrap_or(0);
                clock.sleep(Duration::from_millis(wait)).await;
                at
            };
            // The flush comes first: a stream that never pauses must not put
            // it off.
            tokio::select! {
                biased;
                () = job.services.stopping.cancelled() => return Ok(Followed::Stopping),
                () = cancel.cancelled() => return Ok(Followed::Cancelled),
                at = flush => self.flush(at).await?,
                event = events.recv() => match event {
                    None => break,
                    Some(event) => self.take(event.map_err(cause)?).await?,
                },
            }
            if self.is_over().await {
                break;
            }
        }
        let Some(terminal) = self.terminal.clone() else {
            // A run whose stream just ends would never be finished.
            return Err(cause(AdapterError::EventStream {
                driver: job.origin.driver.clone(),
                session: job.session_id.clone(),
                detached_thread: None,
                raised_by_server: true,
                cause: Some(cause(EndedEarly)),
            }));
        };
        self.finalize(&terminal, None).await?;
        Ok(Followed::Settled)
    }

    async fn take(&mut self, event: AdapterEvent) -> Result<(), Cause> {
        let event = self.job.with_picture_sizes(event).await;
        let routed = self.routing.route(&event);
        if routed.moved_away
            && let AdapterEvent::SubagentUpdated { subagent, .. } = &event
        {
            self.tracker.forget_moved(subagent, &self.routing);
        }
        if !routed.accepted {
            return Ok(());
        }
        let terminal = Terminal::of(&event);
        if terminal.is_some() {
            self.terminal.clone_from(&terminal);
        }
        let own_turn = self.own_turn(&event).cloned();
        if let Some(turn) = &own_turn {
            self.root_turn = Some(turn.clone());
        }
        let now = self.now_ms();
        let part;
        let delivered = match self.streaming.filter(&event, now) {
            Filtered::Whole => Some(&event),
            Filtered::Part(cut) => {
                part = cut;
                Some(&part)
            }
            Filtered::Held => None,
        };
        let started =
            own_turn.filter(|turn| !self.ownership_checked && !is_ended_turn(turn.status));
        let stored = match (delivered, started) {
            (Some(delivered), Some(started)) => {
                self.ownership_checked = true;
                self.store_first(delivered, started.id).await?
            }
            (Some(delivered), None) => self.store(delivered).await?,
            (None, _) => {
                self.reserve(&event).await?;
                false
            }
        };
        match &event {
            AdapterEvent::ThreadUpdated {
                thread,
                pending_background_work,
                ..
            } if thread.id == self.job.origin.provider_thread => {
                if stored {
                    self.job.set_thread((**thread).clone());
                    self.pending_work = *pending_background_work == Some(true)
                        || !thread.pending_background_tasks.is_empty();
                }
            }
            AdapterEvent::TurnItemUpdated { item, .. }
                if item.provider_turn_id() == self.routing.root_turn.as_ref() =>
            {
                self.latest_item_ordinal = self.latest_item_ordinal.max(item.ordinal());
            }
            _ => {}
        }
        if let Some(terminal) = terminal {
            let completed = matches!(terminal.status, TerminalStatus::Completed { .. });
            self.job.launch_over(completed).await;
            self.finalize(&terminal, None).await?;
        }
        let delivered = delivered.is_some();
        self.tracker.observe(&event, &self.routing, delivered);
        Ok(())
    }

    /// A snapshot of the turn of this attempt on the run's native thread.
    fn own_turn<'a>(&self, event: &'a AdapterEvent) -> Option<&'a ProviderTurn> {
        let AdapterEvent::TurnUpdated { turn, .. } = event else {
            return None;
        };
        let origin = &self.job.origin;
        (turn.run_attempt_id.as_ref() == Some(&origin.attempt)
            && turn.provider_thread_id == origin.provider_thread)
            .then_some(turn)
    }

    /// True when something was written.
    async fn store(&mut self, event: &AdapterEvent) -> Result<bool, Cause> {
        let mut wait = FIRST_RETRY;
        loop {
            match self.store_now(event).await {
                Err(error) if self.finalized => {
                    if !self.outlive(&error, &mut wait).await {
                        return Ok(false);
                    }
                }
                stored => return stored,
            }
        }
    }

    /// After a failed write of a run that is over. It cannot be failed any more,
    /// and if nobody followed the events, the children it still tracks would be at
    /// work for good (`outliveFailedWrite`, upstream af6c27959). So the events wait
    /// for a write that can succeed later, in their order, and one that never can
    /// is passed over. True to try again.
    async fn outlive(&mut self, error: &Cause, wait: &mut Duration) -> bool {
        let run = &self.job.origin.run;
        let retrying = is_storage_unavailable(&**error);
        // Once for each held write: a line for each try would go to the same full disk.
        if !retrying || *wait == FIRST_RETRY {
            tracing::warn!(%run, retrying, source = ?error, "an event after the end of its run was not stored");
        }
        if !retrying {
            return false;
        }
        self.delayed = true;
        let pause = self.job.services.env().clock.sleep(*wait);
        *wait = (*wait * 2).min(LONGEST_RETRY);
        self.job.unless_stopping(pause).await.is_some()
    }

    async fn store_now(&mut self, event: &AdapterEvent) -> Result<bool, Cause> {
        let origin = &self.job.origin;
        let own_thread = matches!(event, AdapterEvent::ThreadUpdated { thread, .. }
            if thread.id == origin.provider_thread);
        let ended = self.terminal.is_some();
        let condition = match (own_thread, ended) {
            (false, _) if self.delayed => While::NotEndedSince,
            (false, _) => While::Always,
            (true, false) => While::Running,
            (true, true) => While::OwnsThread,
        };
        let ingestor = &self.job.services.ingestor;
        let stored = ingestor.ingest(&origin.source(), event, condition).await;
        let stored = stored.map_err(cause)?;
        self.job.report_limits(event, &stored).await;
        let stored = !stored.is_empty();
        self.owner_lost |= condition == While::OwnsThread && !stored;
        Ok(stored)
    }

    /// The first snapshot of the turn. A Stop reads the stored turns under the
    /// thread's lock, so it either sees this one or has ended the run already.
    async fn store_first(
        &mut self,
        event: &AdapterEvent,
        turn: ProviderTurnId,
    ) -> Result<bool, Cause> {
        let job = Arc::clone(&self.job);
        let dispatcher = job.services.ingestor.dispatcher.get();
        let lock = dispatcher.lock_thread(&job.origin.thread).await;
        // Never waits for the disk: the lock is held.
        let stored = self.store_now(event).await?;
        let owned = job.controls.should_start_turn().await.unwrap_or(true);
        drop(lock);
        if !owned {
            // Not awaited: the agent can wait for its events to be read first.
            let stop = Arc::clone(&job);
            job.services.tasks.spawn(async move {
                let input = InterruptTurn {
                    provider_thread: stop.thread(),
                    provider_turn_id: turn,
                    request_runtime_restart: false,
                };
                let stopped = stop.unless_stopping(stop.session.interrupt_turn(input));
                if let Some(Err(error)) = stopped.await {
                    let run = &stop.origin.run;
                    tracing::warn!(%run, %error, "a turn that started after Stop was not interrupted");
                }
            });
        }
        Ok(stored)
    }

    async fn reserve(&mut self, event: &AdapterEvent) -> Result<(), Cause> {
        let AdapterEvent::TurnItemUpdated { item, .. } = event else {
            return Ok(());
        };
        if self.reserved.contains(item.id()) {
            return Ok(());
        }
        let job = Arc::clone(&self.job);
        let mut wait = FIRST_RETRY;
        loop {
            let sink = job.services.sink();
            let reserved = sink.reserve_turn_item(item.thread_id(), item.id(), item.run_id());
            match reserved.await.map_err(cause) {
                Ok(()) => break,
                Err(error) if self.finalized => {
                    if !self.outlive(&error, &mut wait).await {
                        break;
                    }
                }
                Err(error) => return Err(error),
            }
        }
        self.reserved.insert(item.id().clone());
        Ok(())
    }

    /// Writes the text that has been waiting for the rest of its paragraph.
    async fn flush(&mut self, due: i64) -> Result<(), Cause> {
        // The wall clock can still read a moment before the time slept to.
        let now = self.now_ms().max(due);
        for event in self.streaming.take_flushes(now) {
            let thread = match &event {
                AdapterEvent::MessageUpdated(message) => &message.thread_id,
                AdapterEvent::TurnItemUpdated { item, .. } => item.thread_id(),
                _ => continue,
            };
            // The end of the run closed its own messages.
            if self.finalized && *thread == self.job.origin.thread {
                continue;
            }
            // The child can belong to another run by now.
            if !self.routing.route(&event).accepted {
                continue;
            }
            self.store(&event).await?;
            self.tracker.observe(&event, &self.routing, true);
        }
        Ok(())
    }

    async fn is_over(&self) -> bool {
        let Some(terminal) = &self.terminal else {
            return false;
        };
        if terminal.children_end().is_some() {
            let failed = matches!(terminal.status, TerminalStatus::Failed(_));
            return !failed || self.owner_lost || !self.has_background_work().await;
        }
        // A later run of the thread does not end this: late results of children
        // and commands are still stored here.
        self.tracker.children_settled()
            && self.tracker.background_settled()
            && (self.owner_lost || !self.has_background_work().await)
    }

    async fn has_background_work(&self) -> bool {
        let thread = self.job.thread();
        self.pending_work || self.job.session.has_background_work(Some(&thread)).await
    }

    fn close(&mut self) {
        self.finalized = true;
        self.hold = None;
    }

    /// The end the agent reported.
    async fn finalize(
        &mut self,
        terminal: &Terminal,
        abandoned: Option<&ProviderTurn>,
    ) -> Result<(), Cause> {
        if self.finalized {
            return Ok(());
        }
        let children_end = terminal.children_end();
        let end = end_of(&terminal.status);
        // A handoff to another folder stops the turn that asked for it. That
        // run is complete, unless the user pressed Stop at the same moment.
        let handed_off = end == End::Interrupted && self.job.controls.workspace_moved().await;
        if !handed_off
            || !self
                .write_end(terminal, End::Completed, children_end, abandoned)
                .await?
        {
            self.write_end(terminal, end, children_end, abandoned)
                .await?;
        }
        if children_end.is_some() {
            self.tracker.open = OpenWork::default();
            self.flush_closed = true;
        }
        self.close();
        Ok(())
    }

    async fn write_end(
        &self,
        terminal: &Terminal,
        end: End,
        children_end: Option<End>,
        abandoned: Option<&ProviderTurn>,
    ) -> Result<bool, Cause> {
        let job = &self.job;
        let controls = &job.controls;
        let handoffs = if terminal.prompt_dropped {
            controls.dropped_inline_handoffs().await
        } else {
            Vec::new()
        };
        let thread = job.thread();
        let at = job.now();
        if !controls.should_finalize().await? {
            let mut interrupted = None;
            if end == End::Interrupted && controls.has_unpaired_interrupt_request().await {
                interrupted = Some((&thread.id, controls.interrupt_reason().await));
            }
            let env = job.services.env();
            let events = job.records.late(env, interrupted, &handoffs, at);
            if !events.is_empty() {
                let write = Write {
                    events,
                    ..Write::default()
                };
                job.services.sink().write(write).await.map_err(cause)?;
            }
            return Ok(false);
        }
        let asked = match end {
            End::Interrupted => controls.interrupt_reason().await,
            _ => None,
        };
        let finish = Finish {
            thread: &thread,
            end,
            disposition: terminal.disposition,
            reason: asked.or_else(|| terminal.reason()),
            // Storing the report itself stored its row.
            failure: None,
            children: children_end.map(|end| (&self.tracker.open, end)),
            abandoned_turn: abandoned,
            lost_tool_calls: &[],
            handoffs: &handoffs,
            at,
        };
        let handed_off = end == End::Completed && children_end.is_some();
        job.write(&finish, handed_off).await.map_err(cause)
    }

    /// Ends the run after its prompt was not accepted.
    pub async fn end_unstarted(&mut self, failure: ProviderFailure) {
        if !self.finalized {
            self.end_failed(failure, self.job.failed_turn.clone(), None, &[], &[])
                .await;
        }
    }

    async fn end_failed(
        &mut self,
        failure: ProviderFailure,
        turn: ProviderTurnId,
        abandoned: Option<&ProviderTurn>,
        lost_tool_calls: &[TurnItem],
        handoffs: &[ContextHandoff],
    ) {
        let place = self.job.failure_place(turn, self.latest_item_ordinal + 1);
        let finish = Finish {
            thread: &self.job.thread(),
            end: End::Failed,
            disposition: Disposition::Reusable,
            reason: None,
            failure: Some((place, failure)),
            children: Some((&self.tracker.open, End::Failed)),
            abandoned_turn: abandoned,
            lost_tool_calls,
            handoffs,
            at: self.job.now(),
        };
        self.job.fail(&finish).await;
        self.tracker.open = OpenWork::default();
        self.close();
    }

    /// Ends the run, or what is left of it, after an error in following it.
    pub async fn end_after(&mut self, error: Cause) {
        let job = Arc::clone(&self.job);
        let run = &job.origin.run;
        job.launch_over(false).await;
        let at = job.now();
        let (detached, lost) = match error.downcast_ref() {
            Some(AdapterError::EventStream {
                detached_thread,
                raised_by_server,
                ..
            }) => (
                detached_thread.as_ref() == Some(&job.origin.thread),
                // The agent is gone. When the server ended the session, whoever
                // did it settles its work, and after a failed write the work can
                // still report.
                !raised_by_server,
            ),
            _ => (false, false),
        };
        let root_turn = self.root_turn.clone();
        let interrupted = root_turn
            .as_ref()
            .filter(|turn| !is_ended_turn(turn.status))
            .map(|turn| ProviderTurn {
                status: End::Interrupted.into(),
                completed_at: Some(at),
                ..turn.clone()
            });
        if detached && job.controls.workspace_moved().await {
            let terminal = Terminal {
                status: TerminalStatus::Interrupted { reason: None },
                disposition: Disposition::Reusable,
                prompt_dropped: false,
            };
            match self.finalize(&terminal, interrupted.as_ref()).await {
                Ok(()) => return self.end_lost_work(at).await,
                Err(error) => {
                    tracing::warn!(%run, source = ?error, "a run was not settled after its workspace handoff");
                }
            }
        }
        tracing::warn!(%run, source = ?error, "following a turn failed");
        if self.finalized {
            if lost {
                self.end_lost_work(at).await;
            }
            return;
        }
        let live = self.routing.root_turn.clone();
        let live = live.filter(|_| !self.routing.root_ended);
        let abandoned = match live {
            Some(turn) if self.interrupt(&turn).await => interrupted.or(root_turn.clone()),
            // The turn may still be at work: its row stays as it was.
            Some(_) => root_turn.clone(),
            None => None,
        };
        let terminal = self.terminal.as_ref();
        let dropped = terminal.is_some_and(|terminal| terminal.prompt_dropped)
            || root_turn.is_some_and(|turn| turn.prompt_dropped.is_some());
        let handoffs = if dropped {
            job.controls.dropped_inline_handoffs().await
        } else {
            Vec::new()
        };
        let mut lost_tool_calls = Vec::new();
        if lost {
            let own_thread = HashSet::from([job.origin.thread.clone()]);
            match self.unsettled(own_thread).await {
                Ok(stored) => lost_tool_calls.extend(
                    stored
                        .items
                        .into_values()
                        .filter(|item| self.tracker.root_tool_calls.contains(item.id())),
                ),
                Err(error) => {
                    tracing::warn!(%run, source = ?error, "lost tool calls could not be read");
                }
            }
        }
        let fault: Fault = job.fault(error);
        self.end_failed(
            server_failure(&fault),
            job.failed_turn.clone(),
            abandoned.as_ref(),
            &lost_tool_calls,
            &handoffs,
        )
        .await;
    }

    /// Nothing reads the agent's events any more, so it must not go on.
    async fn interrupt(&self, turn: &ProviderTurnId) -> bool {
        let job = &self.job;
        let input = InterruptTurn {
            provider_thread: job.thread(),
            provider_turn_id: turn.clone(),
            request_runtime_restart: true,
        };
        let clock = &job.services.env().clock;
        let interrupt = async {
            let interrupt = async { job.session.interrupt_turn(input).await.map_err(cause) };
            crate::job::caught(interrupt).await
        };
        let run = &job.origin.run;
        match timeout(&**clock, INTERRUPT_LIMIT, interrupt).await {
            Some(Ok(())) => true,
            Some(Err(error)) => {
                tracing::warn!(%run, source = ?error, "the turn of a failed run was not interrupted");
                false
            }
            None => {
                tracing::warn!(%run, "the agent did not answer the interrupt of a failed run");
                false
            }
        }
    }

    /// The stored rows of the open work this run knows of on these threads.
    async fn unsettled(&self, threads: HashSet<ThreadId>) -> Result<Unsettled, Cause> {
        let open = &self.tracker.open;
        let mut unsettled = Unsettled::default();
        let mut items: HashSet<&TurnItemId> = self.tracker.root_tool_calls.iter().collect();
        items.extend(open.child_items.keys());
        items.extend(open.subagent_items.values().map(ItemFields::id));
        for thread in threads {
            let nodes = open.nodes.values().filter(|node| node.thread_id == thread);
            let nodes = nodes.map(|node| node.id.clone());
            let subagents = open.subagents.values().filter(|s| s.thread_id == thread);
            let ids: Vec<NodeId> = nodes.chain(subagents.map(|s| s.id.clone())).collect();
            let Some(stored) = self.job.controls.unsettled_work(&thread, &ids).await? else {
                continue;
            };
            for subagent in stored.subagents {
                if open.subagents.contains_key(&subagent.id) && subagent.status.active() {
                    unsettled.subagents.insert(subagent.id.clone(), subagent);
                }
            }
            for node in stored.nodes {
                if open.nodes.contains_key(&node.id) && node.status.active() {
                    unsettled.nodes.insert(node.id.clone(), node);
                }
            }
            for item in stored.turn_items {
                if items.contains(item.id()) && item.is_active() {
                    unsettled.items.insert(item.id().clone(), item);
                }
            }
        }
        Ok(unsettled)
    }

    /// Work that outlived the run died with the agent. A Stop can settle a row
    /// at the same time, so each is written only while it is unchanged.
    async fn end_lost_work(&mut self, at: Timestamp) {
        if let Err(error) = self.write_lost_work(at).await {
            let run = &self.job.origin.run;
            tracing::warn!(%run, source = ?error, "work lost with the agent was not ended");
            return;
        }
        self.tracker.open = OpenWork::default();
        self.tracker.root_tool_calls.clear();
    }

    async fn write_lost_work(&self, at: Timestamp) -> Result<(), Cause> {
        let job = &self.job;
        let (run, env, sink) = (&job.records.run, job.services.env(), job.services.sink());
        let open = &self.tracker.open;
        let mut threads = HashSet::from([run.thread_id.clone()]);
        threads.extend(open.subagents.values().map(|s| s.thread_id.clone()));
        threads.extend(open.nodes.values().map(|node| node.thread_id.clone()));
        threads.extend(open.child_items.values().map(|i| i.thread_id().clone()));
        let stored = self.unsettled(threads).await?;
        for (id, subagent) in &stored.subagents {
            let child = subagent.child_thread_id.as_ref();
            let mut work = OpenWork::default();
            work.subagents.insert(id.clone(), subagent.clone());
            let item = open.subagent_items.get(id).map(ItemFields::id);
            if let Some(item) = item.and_then(|item| stored.items.get(item)) {
                work.subagent_items.insert(id.clone(), item.clone());
            }
            let items = stored.items.iter().filter(|(id, item)| {
                open.child_items.contains_key(*id) && Some(item.thread_id()) == child
            });
            work.child_items
                .extend(items.map(|(id, item)| (id.clone(), item.clone())));
            let nodes = stored.nodes.iter();
            let nodes = nodes.filter(|(node, row)| *node == id || Some(&row.thread_id) == child);
            work.nodes
                .extend(nodes.map(|(id, node)| (id.clone(), node.clone())));
            work.child_threads.extend(child.cloned());
            let write = Write {
                events: end_children(env, run, &work, End::Failed, at),
                guard: Guard::SubagentUnchanged(Box::new(subagent.clone())),
                ..Write::default()
            };
            sink.write(write).await.map_err(cause)?;
        }
        for item in stored.items.values() {
            if self.tracker.root_tool_calls.contains(item.id()) {
                let write = Write {
                    events: vec![ended_item(env, run, item, End::Interrupted.into(), at)],
                    guard: Guard::TurnItemUnchanged(Box::new(item.clone())),
                    ..Write::default()
                };
                sink.write(write).await.map_err(cause)?;
            }
        }
        Ok(())
    }
}
