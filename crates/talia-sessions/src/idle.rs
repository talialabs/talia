//! Ends what nobody uses: a process some minutes after its last turn, and
//! before that the native threads of a process that others still use
//! (`ProviderSessionManager.ts` 732-790, 1997-2162, 2486-2816).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2DelegatedCompletionTaskDeliveryState as Delivery,
    OrchestrationV2SubagentOrigin as Origin, OrchestrationV2SubagentStatus as SubagentStatus,
};
use talia_kernel::*;
use talia_model::*;
use talia_provider::*;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::manager::{Inner, Live, Release};

const TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// What the agent knows is lost with its process, so it is kept for longer.
const TIMEOUT_WITHOUT_RESUME: Duration = Duration::from_secs(30 * 60);
/// How long silent work keeps a process that it would outlive.
const LONGEST_PIN_MS: i64 = 4 * 60 * 60 * 1000;
const UNLOAD_TIMEOUT: Duration = Duration::from_secs(10);

/// Stops when dropped.
pub(crate) struct Timer {
    pub number: u64,
    _stop: DropGuard,
}

/// A native thread that was loaded into a shared process.
pub(crate) struct IdleThread {
    pub thread_id: ThreadId,
    provider_thread: ProviderThread,
    /// Another one for every use and every timer.
    pub(crate) generation: u64,
    /// Runs while no turn uses it.
    timer: Option<Timer>,
}

/// What a timer looks at.
enum Watched {
    /// The process, with the number of the timer.
    Process(u64),
    /// A native thread, with the generation of the timer.
    Thread(ProviderThreadId, u64),
}

pub(crate) enum Checked {
    /// Nothing to end, or it is ended.
    Done,
    /// It still works. Look again after the same time.
    Later,
    EndProcess,
}

/// How far the parent of a finished delegated task has its result. The agents'
/// own clients list the task's thread like any other, so it is archived then.
#[derive(PartialEq)]
enum Delegated {
    AwaitingDelivery,
    Delivered,
}

/// Whether a new process could go on with what this one knows.
fn can_resume(runtime: &dyn SessionRuntime) -> bool {
    let known = runtime.features().can_resume_after_restart;
    let turns = &runtime.provider_session().capabilities.turns;
    known.unwrap_or(turns.supports_native_resume.flatten() == Some(true))
}

fn timeout_of(runtime: &dyn SessionRuntime) -> Duration {
    if let Some(timeout) = runtime.idle_timeout_ms() {
        return Duration::from_millis(timeout.max(1));
    }
    if can_resume(runtime) {
        TIMEOUT
    } else {
        TIMEOUT_WITHOUT_RESUME
    }
}

impl Inner {
    fn number(&self) -> u64 {
        self.numbers.fetch_add(1, Ordering::Relaxed)
    }

    fn timer(&self, number: u64) -> (Timer, CancellationToken) {
        let stopped = self.stopping.child_token();
        let timer = Timer {
            number,
            _stop: stopped.clone().drop_guard(),
        };
        (timer, stopped)
    }

    /// Somebody uses the process (`touchActivity`): its idle time begins again,
    /// unless a turn runs.
    pub fn touch(self: &Arc<Self>, live: &Arc<Live>) {
        self.restart_idle_time(live, false);
    }

    /// Work in the background that still says something may go on for longer.
    pub fn agent_reported(self: &Arc<Self>, live: &Arc<Live>) {
        self.restart_idle_time(live, true);
    }

    /// For output, which can be a lot.
    pub fn touch_pinned(self: &Arc<Self>, live: &Arc<Live>) {
        if self.entry(live, |entry| entry.pinned_since.is_some()) == Some(true) {
            self.agent_reported(live);
        }
    }

    fn restart_idle_time(self: &Arc<Self>, live: &Arc<Live>, unpin: bool) {
        let number = self.number();
        let (timer, stopped) = self.timer(number);
        let started = self.entry(live, |entry| {
            if entry.is_busy() {
                return false;
            }
            entry.idle = Some(timer);
            if unpin {
                entry.pinned_since = None;
            }
            true
        });
        if started == Some(true) {
            self.watch(live, stopped, Watched::Process(number));
        }
    }

    /// The thread is about to be loaded or to get a turn (`holdThreadLoaded`).
    pub fn hold_loaded(&self, live: &Live, thread_id: &ThreadId, native: &ProviderThread) {
        let can_unload = live.shared && live.runtime.features().unload_thread;
        if !can_unload || native.native_thread_ref.is_none() {
            return;
        }
        let held = IdleThread {
            thread_id: thread_id.clone(),
            provider_thread: native.clone(),
            generation: self.number(),
            timer: None,
        };
        self.entry(live, |entry| {
            entry.idle_threads.insert(native.id.clone(), held)
        });
    }

    /// `scheduleThreadUnload`
    pub fn unload_when_idle(self: &Arc<Self>, live: &Arc<Live>, native: &ProviderThreadId) {
        let generation = self.number();
        let (timer, stopped) = self.timer(generation);
        let started = self.entry(live, |entry| {
            if entry.is_busy_on(native) {
                return false;
            }
            let Some(idle) = entry.idle_threads.get_mut(native) else {
                return false;
            };
            idle.generation = generation;
            idle.timer = Some(timer);
            true
        });
        if started == Some(true) {
            self.watch(live, stopped, Watched::Thread(native.clone(), generation));
        }
    }

    /// `checkWhenIdle`
    fn watch(self: &Arc<Self>, live: &Arc<Live>, stopped: CancellationToken, what: Watched) {
        let (inner, live) = (Arc::clone(self), Arc::clone(live));
        let timeout = timeout_of(&*live.runtime);
        // A process with a settings change to take up does not wait.
        let first = match &what {
            Watched::Process(_) if live.launch.superseded() => Duration::ZERO,
            _ => timeout,
        };
        let mut sleep = self.env().clock.sleep(first);
        let held_until = self.held_for_viewers(&live);
        let tasks = live.tasks.clone();
        tasks.spawn(async move {
            let look = async {
                loop {
                    sleep.await;
                    inner.wait_for_viewers(&live, &what, held_until, timeout).await;
                    let checked = match &what {
                        Watched::Process(timer) => inner.check_process(&live, *timer).await,
                        Watched::Thread(native, generation) => {
                            inner.unload_idle(&live, native, *generation, false).await
                        }
                    };
                    if !matches!(checked, Checked::Later) {
                        return checked;
                    }
                    sleep = inner.env().clock.sleep(timeout);
                }
            };
            let checked = stopped.run_until_cancelled(look).await;
            // Not above: the release takes the entry, and with it this timer.
            if let (Some(Checked::EndProcess), Watched::Process(timer)) = (checked, &what) {
                let mut release = Release::new(ReleaseReason::IdleTimeout, None).only(&live);
                release.if_idle = Some(*timer);
                if let Err(error) = inner.release(&live.id, release).await {
                    tracing::warn!(session = %live.id, %error, "could not record the end of an idle session");
                }
            }
        });
    }

    /// Until when a viewer of a thread keeps it loaded, counted from now: only
    /// in a shared process of an agent that asks for it, which could resume and
    /// has no idle time of its own.
    fn held_for_viewers(&self, live: &Live) -> Option<i64> {
        let held = live.runtime.viewed_idle_timeout_ms()?;
        let applies =
            live.shared && live.runtime.idle_timeout_ms().is_none() && can_resume(&*live.runtime);
        applies.then(|| {
            let held = i64::try_from(held).unwrap_or(i64::MAX);
            self.env().clock.now_millis().saturating_add(held)
        })
    }

    /// Returns when nobody looks any more, or when a viewer has held it long
    /// enough. A process that takes up new settings does not wait.
    async fn wait_for_viewers(
        &self,
        live: &Live,
        what: &Watched,
        until: Option<i64>,
        timeout: Duration,
    ) {
        let Some(until) = until else { return };
        while !live.launch.superseded() && self.looked_at(live, what) {
            let remaining = until.saturating_sub(self.env().clock.now_millis());
            let Ok(remaining @ 1..) = u64::try_from(remaining) else {
                return;
            };
            let next = timeout.min(Duration::from_millis(remaining));
            tokio::select! {
                () = self.env().clock.sleep(next) => {}
                () = live.runtime.viewed_idle_invalidated() => return,
            }
        }
    }

    /// Whether somebody looks at a thread loaded here, or at the one whose
    /// native thread the timer would unload (`isViewed`).
    fn looked_at(&self, live: &Live, what: &Watched) -> bool {
        let Some(viewers) = self.deps.viewers.get() else {
            return false;
        };
        let threads = self.entry(live, |entry| match what {
            Watched::Process(_) => entry.loaded.keys().cloned().collect(),
            Watched::Thread(native, _) => {
                let idle = entry.idle_threads.get(native);
                let loaded = idle.filter(|idle| {
                    let key = entry.loaded.get(&idle.thread_id);
                    key.is_some_and(|key| key.is_of(&idle.provider_thread))
                });
                Vec::from_iter(loaded.map(|idle| idle.thread_id.clone()))
            }
        });
        let threads = threads.unwrap_or_default();
        threads.iter().any(|thread| viewers.is_viewed(thread))
    }

    /// `releaseIfStillIdle`
    async fn check_process(self: &Arc<Self>, live: &Arc<Live>, timer: u64) -> Checked {
        let idle = self.entry(live, |entry| {
            let threads = entry.idle_threads.iter();
            let threads = threads.map(|(id, idle)| {
                let thread_id = idle.thread_id.clone();
                (id.clone(), thread_id, idle.generation)
            });
            let attached = entry.attached.iter().cloned().collect::<Vec<_>>();
            let found = (
                entry.pinned_since,
                threads.collect::<Vec<_>>(),
                attached,
                entry.holds_compaction(),
            );
            entry.is_idle(timer).then_some(found)
        });
        let Some((pinned_since, threads, attached, compacting)) = idle.flatten() else {
            return Checked::Done;
        };
        let works = live.runtime.has_background_work(None).await;
        // Work that ends with its process is never cut off.
        let tied = works && live.runtime.features().background_tasks_end_with_process;
        // Nor is a server the agent started, which closing the process kills.
        let serves = !tied && self.serves(&attached).await;
        // Releasing the session would drop its copies, made or being made.
        let mut pending = works || serves || compacting;
        for (_, thread_id, _) in &threads {
            // Closed now, the thread of a finished task would never be archived.
            pending = pending || self.awaits_delivery(thread_id).await;
        }
        if pending {
            let now = self.env().clock.now_millis();
            let since = pinned_since.unwrap_or(now);
            if tied || serves || now - since < LONGEST_PIN_MS {
                let still = self.entry(live, |entry| {
                    let still = entry.is_idle(timer);
                    if still {
                        entry.pinned_since = Some(since);
                    }
                    still
                });
                if still != Some(true) {
                    return Checked::Done;
                }
                tracing::debug!(session = %live.id, pinned_ms = now - since, listening_agent_server = serves, "an idle session still works");
                return Checked::Later;
            }
            tracing::warn!(session = %live.id, pinned_ms = now - since, "ending an idle session whose work went silent");
        }
        for (native, _, generation) in &threads {
            self.unload_idle(live, native, *generation, true).await;
        }
        Checked::EndProcess
    }

    /// Unloads a native thread. With `only_to_archive` only one that is to be
    /// archived, because the process ends anyway.
    pub(crate) async fn unload_idle(
        self: &Arc<Self>,
        live: &Arc<Live>,
        native: &ProviderThreadId,
        generation: u64,
        only_to_archive: bool,
    ) -> Checked {
        let found = self.entry(live, |entry| {
            let idle = entry.idle_threads.get(native)?;
            (idle.generation == generation)
                .then(|| (idle.thread_id.clone(), idle.provider_thread.clone()))
        });
        let Some((thread_id, native_thread)) = found.flatten() else {
            return Checked::Done;
        };
        // The timer that runs this, once it is taken from the entry. Dropping
        // it stops what is still to be done here.
        let _running: Option<Timer>;
        {
            let key = (live.id.clone(), thread_id.clone());
            let _attaching = self.attach_locks.lock(key).await;
            let still = self.entry(live, |entry| {
                let idle = entry.idle_threads.get(native);
                idle.is_some_and(|idle| idle.generation == generation)
                    && entry.attached.contains(&thread_id)
                    && !entry.is_busy_on(native)
            });
            if still != Some(true) {
                return Checked::Done;
            }
            // Unloading would end commands that run in the background, and
            // the servers the agent started.
            if live.runtime.has_background_work(Some(&native_thread)).await
                || (!only_to_archive && self.serves(std::slice::from_ref(&thread_id)).await)
            {
                return Checked::Later;
            }
            let delegated = self.delegated(&thread_id).await;
            if delegated == Some(Delegated::AwaitingDelivery) {
                return Checked::Later;
            }
            let archive = delegated == Some(Delegated::Delivered);
            if only_to_archive && !archive {
                return Checked::Done;
            }
            let taken = self.entry(live, |entry| {
                let idle = entry.idle_threads.get(native)?;
                if idle.generation != generation {
                    return None;
                }
                let idle = entry.idle_threads.shift_remove(native)?;
                // The thread may have moved on to another native thread.
                let loaded = entry.loaded.get(&thread_id);
                let was_loaded = loaded.is_none_or(|key| key.is_of(&native_thread));
                if was_loaded {
                    entry.loaded.remove(&thread_id);
                }
                Some((idle, was_loaded))
            });
            let Some((idle, was_loaded)) = taken.flatten() else {
                return Checked::Done;
            };
            _running = idle.timer;
            match self.unload(live, &native_thread, archive).await {
                Ok(()) if was_loaded => self.leave_idle(live, &thread_id).await,
                Ok(()) => {}
                Err(error) => {
                    tracing::warn!(session = %live.id, thread = %thread_id, %error, "could not unload an idle thread");
                }
            }
        }
        if !only_to_archive {
            // The agent's subagents keep their own servers until they are
            // unloaded too. Without the lock, because each takes its owner's.
            let fields = [RecordField::ProviderThreads];
            let records = self.records(&thread_id, &fields, RecordFilter::default());
            if let Ok(records) = records.await {
                let mut natives = records.provider_threads;
                natives.retain(|one| {
                    one.provider_session_id.as_ref() == Some(&live.id)
                        && one
                            .app_thread_id
                            .as_ref()
                            .is_some_and(|owner| *owner != thread_id)
                });
                self.unload_unattached(live, &thread_id, natives, true)
                    .await;
            }
        }
        Checked::Done
    }

    /// A thread with nothing loaded does not get the updates of the session.
    async fn leave_idle(&self, live: &Live, thread_id: &ThreadId) {
        let leaves = self.entry(live, |entry| {
            let mut others = entry.idle_threads.values();
            let leaves = !entry.loaded.contains_key(thread_id)
                && !others.any(|other| other.thread_id == *thread_id);
            if leaves {
                entry.attached.shift_remove(thread_id);
                entry.last_detached = Some(thread_id.clone());
                entry.end_routes(thread_id);
            }
            leaves
        });
        if leaves != Some(true) {
            return;
        }
        let write = Write {
            events: vec![self.idle_detach(live, thread_id)],
            ..Write::default()
        };
        if let Err(error) = self.write(write).await {
            tracing::warn!(session = %live.id, thread = %thread_id, %error, "could not record that an idle thread left its session");
        }
    }

    /// `makeIdleDetachEvent`
    pub fn idle_detach(&self, live: &Live, thread_id: &ThreadId) -> Event {
        let detached = ProviderSessionDetached {
            provider_session_id: live.id.clone(),
            detached_at: self.env().now(),
            reason: Some(Some(
                "Idle thread unloaded from the shared provider session.".to_owned(),
            )),
        };
        let body = EventBody::ProviderSessionDetached(Box::new(detached));
        self.session_event(live, thread_id, body)
    }

    /// Unloads those of `natives` whose thread does not use the session
    /// (`unloadUnattachedProviderThreads`). They are what `thread_id` started,
    /// so some belong to other threads.
    pub async fn unload_unattached(
        &self,
        live: &Live,
        thread_id: &ThreadId,
        natives: Vec<ProviderThread>,
        keep_working: bool,
    ) {
        if !live.runtime.features().unload_thread {
            return;
        }
        for native in &natives {
            if native.native_thread_ref.is_none() {
                continue;
            }
            let owner = native.app_thread_id.as_ref().unwrap_or(thread_id);
            let key = (live.id.clone(), owner.clone());
            let _attaching = self.attach_locks.lock(key).await;
            let unattached = self.entry(live, |entry| !entry.attached.contains(owner));
            if unattached != Some(true) {
                continue;
            }
            let is_child = native.owner_node_id.is_some() || owner != thread_id;
            if keep_working && is_child && live.runtime.has_background_work(Some(native)).await {
                continue;
            }
            let archive = self.delegated(owner).await == Some(Delegated::Delivered);
            if archive && live.runtime.is_thread_archived(native) {
                continue;
            }
            if let Err(error) = self.unload(live, native, archive).await {
                tracing::warn!(session = %live.id, thread = %owner, %error, "could not unload a thread that left its session");
            }
        }
    }

    async fn unload(
        &self,
        live: &Live,
        native: &ProviderThread,
        archive: bool,
    ) -> Result<(), Cause> {
        if archive {
            let archived = self.in_time(live.runtime.archive_thread(native)).await;
            let Err(error) = archived else {
                return Ok(());
            };
            // The thread may still be loaded.
            tracing::warn!(session = %live.id, native = %native.id, %error, "could not archive the thread of a finished task");
        }
        self.in_time(live.runtime.unload_thread(native, false))
            .await
    }

    pub async fn in_time(
        &self,
        unload: impl Future<Output = Result<(), AdapterError>>,
    ) -> Result<(), Cause> {
        let clock = &*self.env().clock;
        let unloaded = talia_prims::timeout(clock, UNLOAD_TIMEOUT, unload).await;
        let unloaded =
            unloaded.ok_or_else(|| cause("The provider thread did not unload in time."))?;
        unloaded.map_err(cause)
    }

    /// Whether an agent of one of these threads left a server that listens
    /// (`hasListeningAgentServerFor`).
    async fn serves(&self, threads: &[ThreadId]) -> bool {
        match self.deps.agent_servers.get() {
            Some(servers) if !threads.is_empty() => servers.listening(threads).await,
            _ => false,
        }
    }

    /// Whether closing this process now would cut off something that no turn
    /// shows (`releaseIfStillIdle`), so that an update leaves it.
    pub(crate) async fn works_on(
        &self,
        live: &Live,
        attached: &[ThreadId],
        threads: &[ThreadId],
    ) -> bool {
        if live.runtime.has_background_work(None).await || self.serves(attached).await {
            return true;
        }
        for thread_id in threads {
            if self.awaits_delivery(thread_id).await {
                return true;
            }
        }
        false
    }

    async fn awaits_delivery(&self, thread_id: &ThreadId) -> bool {
        self.delegated(thread_id).await == Some(Delegated::AwaitingDelivery)
    }

    /// `delegatedChildArchive`. `None` for a thread that is no finished task, or
    /// when that cannot be read.
    async fn delegated(&self, thread_id: &ThreadId) -> Option<Delegated> {
        let latest = RecordFilter {
            run_statuses: Some(Vec::new()),
            include_latest_run: true,
            ..RecordFilter::default()
        };
        let child = self.records(thread_id, &[RecordField::Runs], latest).await;
        let child = child.ok()?;
        // A later task of the thread names its run, the first one is what the
        // thread was forked from.
        let run = child.runs.into_iter().next_back();
        let task = run.and_then(|run| run.delegated_task_id.flatten());
        let task = task.or(match child.thread.forked_from {
            Some(ForkedFrom::Node(node)) => Some(node.node_id),
            _ => None,
        })?;
        let parent = child.thread.lineage.parent_thread_id?;
        let only = RecordFilter {
            subagent_ids: Some(vec![task]),
            ..RecordFilter::default()
        };
        let parent = self.records(&parent, &[RecordField::Subagents], only).await;
        let task = parent.ok()?.subagents.into_iter().next()?;
        if task.origin != Origin::AppOwned
            || task.child_thread_id.as_ref() != Some(thread_id)
            || task.status != SubagentStatus::Completed
        {
            return None;
        }
        match task.completion_delivery.flatten()?.state {
            Delivery::Pending | Delivery::Claimed => Some(Delegated::AwaitingDelivery),
            Delivery::Delivered | Delivery::Acknowledged => Some(Delegated::Delivered),
            Delivery::Disposed => None,
        }
    }
}
