//! Clients that follow a terminal, and the size they share.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use talia_contracts::{NonBlankString, lit};
use talia_contracts_rpc as wire;
use talia_contracts_rpc::{TerminalAttachStreamEvent as Event, TerminalSessionSnapshot};

use super::lifecycle::OpenRequest;
use super::session::{Cursor, Key, activity};
use super::{Delivery, Inner, Listener, State, Terminals, Viewer, detached, is_running};
use crate::error::TerminalError;
use crate::output::{MAX_QUEUED_BYTES, OutputQueue, Pulled};
use crate::sequence::retain_snapshot_history;

#[derive(Clone, Debug, Default)]
pub struct AttachRequest {
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: Option<String>,
    pub worktree_path: Option<Option<NonBlankString>>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub env: BTreeMap<String, String>,
    pub unset_env: BTreeSet<String>,
    pub stop_on_settle: Option<bool>,
    pub restart_if_not_running: bool,
    /// The client comes back: a closed terminal stays closed.
    pub resume: bool,
    pub cursor: Cursor,
}

/// Follows a terminal that exists, without changing it.
#[derive(Clone, Debug, Default)]
pub struct ObserveRequest {
    pub thread_id: String,
    pub terminal_id: String,
    pub cursor: Cursor,
}

/// Where a viewer's output left off, so a later snapshot can resend the queries
/// it never got. No generation after a clear, which starts one no client hears
/// of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Delivered {
    pub sequence: u64,
    pub generation: Option<String>,
}

impl State {
    /// The smallest viewer bounds each side, so all can draw the whole grid.
    pub(super) fn shared_grid(&self, key: &Key) -> Option<(u16, u16)> {
        let viewers = self.viewers.get(key)?;
        viewers
            .values()
            .filter_map(|viewer| viewer.grid)
            .reduce(|(cols, rows), (c, r)| (cols.min(c), rows.min(r)))
    }

    fn retain_viewer(&mut self, key: &Key, id: &str, grid: Option<(u16, u16)>) {
        let viewers = self.viewers.entry(key.clone()).or_default();
        let viewer = viewers.entry(id.to_owned()).or_default();
        viewer.streams += 1;
        // After a viewer's first size, resizes own it: a retried attach sends
        // the old one.
        viewer.grid = viewer.grid.or(grid);
    }

    /// Whether the viewer left, which can grow the shared grid.
    fn release_viewer(&mut self, key: &Key, id: &str) -> bool {
        let Some(viewers) = self.viewers.get_mut(key) else {
            return false;
        };
        let Some(viewer) = viewers.get_mut(id) else {
            return false;
        };
        viewer.streams -= 1;
        if viewer.streams > 0 {
            return false;
        }
        viewers.remove(id);
        if viewers.is_empty() {
            self.viewers.remove(key);
        }
        true
    }

    pub(super) fn viewer(&mut self, key: &Key, id: &str) -> Option<&mut Viewer> {
        self.viewers.get_mut(key)?.get_mut(id)
    }

    /// A viewer stopped the program: it sees where the terminal is now, not
    /// first all the output that waits for its line.
    pub(super) fn skip_ahead(&self, key: &Key, id: &str) {
        let Some(session) = self.sessions.get(key) else {
            return;
        };
        let history = session.history.value().len();
        for listener in self.listeners.values().filter(|l| l.key == *key) {
            if let (Some((viewer, _)), Some((queue, max))) = (&listener.viewer, &listener.queue)
                && viewer == id
            {
                queue.skip(max.map_or(history, |max| history.min(max)));
            }
        }
    }

    /// The first viewer to answer a terminal query goes on answering until it
    /// leaves or falls behind.
    pub(super) fn accepts_query_reply(&mut self, key: &Key, id: Option<&str>) -> bool {
        let viewers = self.viewers.entry(key.clone()).or_default();
        let viewer = id.and_then(|id| viewers.get(id));
        if id.is_some() && viewer.is_none_or(|viewer| viewer.behind_streams > 0) {
            return false;
        }
        if viewer.is_some_and(|viewer| viewer.answers_queries) {
            return true;
        }
        if viewers
            .values()
            .any(|v| v.answers_queries && v.behind_streams == 0)
        {
            return false;
        }
        for other in viewers.values_mut() {
            other.answers_queries = false;
        }
        if let Some(viewer) = id.and_then(|id| viewers.get_mut(id)) {
            viewer.answers_queries = true;
        }
        true
    }
}

impl Inner {
    /// Sizes a running terminal and tells everybody.
    pub(super) fn resize_to(
        &self,
        state: &mut State,
        key: &Key,
        cols: u16,
        rows: u16,
    ) -> Result<(), TerminalError> {
        let now = self.now();
        let Some(session) = state.sessions.get_mut(key) else {
            return Ok(());
        };
        let Some(process) = session.process.as_ref().filter(|_| is_running(session)) else {
            return Ok(());
        };
        if (session.cols, session.rows) == (cols, rows) {
            return Ok(());
        }
        process
            .resize(cols, rows)
            .map_err(|cause| TerminalError::Resize {
                thread_id: key.0.clone(),
                terminal_id: key.1.clone(),
                pid: process.pid(),
                cols,
                rows,
                cause,
            })?;
        session.cols = cols;
        session.rows = rows;
        let sequence = session.advance(now);
        let event = activity(key, sequence, session, Some((cols, rows)));
        state.publish(key, &event);
        state.metadata_changed(key);
        Ok(())
    }

    fn apply_shared_grid(&self, state: &mut State, key: &Key) -> Result<(), TerminalError> {
        match state.shared_grid(key) {
            Some((cols, rows)) => self.resize_to(state, key, cols, rows),
            None => Ok(()),
        }
    }

    /// Opens or restarts the terminal of an attach if it asks for that. The
    /// caller holds the thread's lock. `false` for a closed terminal that a
    /// resuming client does not open again.
    async fn open_for_attach(
        self: &Arc<Self>,
        request: &AttachRequest,
    ) -> Result<bool, TerminalError> {
        let key = (request.thread_id.clone(), request.terminal_id.clone());
        let (grid, found) = {
            let state = self.state();
            let found = state
                .sessions
                .get(&key)
                .map(|s| (s.process.is_some(), s.cols, s.rows));
            (state.shared_grid(&key), found)
        };
        let cols = grid.map(|g| g.0).or(request.cols);
        let rows = grid.map(|g| g.1).or(request.rows);
        let open = |cwd: String| OpenRequest {
            thread_id: key.0.clone(),
            terminal_id: key.1.clone(),
            cwd,
            worktree_path: request.worktree_path.clone(),
            cols,
            rows,
            env: request.env.clone(),
            unset_env: request.unset_env.clone(),
            stop_on_settle: request.stop_on_settle,
        };
        let Some((running, current_cols, current_rows)) = found else {
            if request.resume && self.state().closed.contains(&key) {
                return Ok(false);
            }
            let Some(cwd) = request.cwd.clone() else {
                return Err(TerminalError::SessionLookup {
                    thread_id: key.0,
                    terminal_id: key.1,
                });
            };
            self.open(open(cwd)).await?;
            return Ok(true);
        };
        if let Some(cwd) = request.cwd.clone()
            && !request.resume
            && !running
            && request.restart_if_not_running
        {
            self.open(open(cwd)).await?;
            return Ok(true);
        }
        let mut state = self.state();
        self.resize_to(
            &mut state,
            &key,
            cols.unwrap_or(current_cols),
            rows.unwrap_or(current_rows),
        )?;
        // Resuming replays the first attach, which can predate a newer setting.
        if let (false, Some(stop), Some(session)) = (
            request.resume,
            request.stop_on_settle,
            state.sessions.get_mut(&key),
        ) {
            session.stop_on_settle = stop;
        }
        Ok(true)
    }
}

enum Source {
    Attach(Box<AttachRequest>),
    Observe(ObserveRequest),
}

impl Source {
    fn cursor(&self) -> &Cursor {
        match self {
            Self::Attach(request) => &request.cursor,
            Self::Observe(request) => &request.cursor,
        }
    }
}

/// A client's cut of a long history.
fn retain(event: &mut Event, cursor: (Option<usize>, bool)) {
    let (Some(max), supports) = cursor else {
        return;
    };
    let snapshot = match event {
        Event::Snapshot(e) => &mut e.snapshot,
        Event::Restarted(e) => &mut e.snapshot,
        _ => return,
    };
    if snapshot.incremental == Some(Some(true)) {
        return;
    }
    let (history, state) = retain_snapshot_history(&snapshot.history, max);
    snapshot.history = history;
    if let Some(state) = state.filter(|_| supports) {
        snapshot.history_sequence_state = Some(Some(state.into()));
    }
}

/// One client following one terminal. Dropping it stops the following.
pub struct OutputStream {
    inner: Arc<Inner>,
    key: Key,
    viewer: String,
    source: Source,
    queue: Arc<OutputQueue>,
    listener: u64,
    behind: Arc<AtomicBool>,
    delivered: Option<Delivered>,
    /// The queries a snapshot resends follow it in the queue, so it counts once
    /// the next event leaves.
    snapshotted: Option<Delivered>,
}

impl std::fmt::Debug for OutputStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputStream")
            .field("viewer", &self.viewer)
            .finish_non_exhaustive()
    }
}

impl OutputStream {
    /// Puts a snapshot into the queue and subscribes, in one hold of the state.
    fn subscribe(&mut self, state: &mut State, snapshot: Option<TerminalSessionSnapshot>) {
        let cursor = self.source.cursor();
        let cursor = (cursor.max_history_bytes, cursor.supports_sequence_state);
        let through = snapshot
            .as_ref()
            .and_then(|s| Some((s.sequence??, s.session_generation.clone()??)));
        let mut first = match snapshot {
            Some(snapshot) => Event::Snapshot(Box::new(wire::TerminalAttachStreamEventSnapshot {
                r#type: lit::Snapshot,
                snapshot,
            })),
            None => Event::Closed(wire::TerminalAttachStreamEventClosed {
                thread_id: self.key.0.clone(),
                terminal_id: self.key.1.clone(),
                sequence: None,
                r#type: lit::Closed,
            }),
        };
        retain(&mut first, cursor);
        self.queue.push(first);

        // History strips queries, so resend those this viewer never got; the
        // reply owner check drops answers to ones another viewer gave.
        if let (Some(delivered), Some((through, generation)), Some(session)) =
            (&self.delivered, through, state.sessions.get(&self.key))
            && generation.as_str() == session.generation
            && delivered
                .generation
                .as_ref()
                .is_none_or(|g| *g == session.generation)
        {
            let missed = session.omitted_between(delivered.sequence, through);
            if !missed.is_empty() {
                self.queue
                    .push(Event::Output(wire::TerminalAttachStreamEventOutput {
                        thread_id: self.key.0.clone(),
                        terminal_id: self.key.1.clone(),
                        sequence: None,
                        r#type: lit::Output,
                        data: missed,
                    }));
            }
        }

        let queue = Arc::clone(&self.queue);
        // Still there when the queue was skipped and nothing came since.
        state.listeners.remove(&self.listener);
        self.listener = state.next_id();
        state.listeners.insert(
            self.listener,
            Listener {
                key: self.key.clone(),
                viewer: Some((self.viewer.clone(), Arc::clone(&self.behind))),
                queue: Some((Arc::clone(&self.queue), cursor.0)),
                listen: Box::new(move |event| {
                    let mut event = event.clone();
                    retain(&mut event, cursor);
                    if queue.push(event) {
                        Delivery::Keep
                    } else {
                        Delivery::Overflowed
                    }
                }),
            },
        );
    }

    fn catch_up(&mut self) {
        if self.behind.swap(false, Ordering::SeqCst) {
            let mut state = self.inner.state();
            if let Some(viewer) = state.viewer(&self.key, &self.viewer) {
                viewer.behind_streams = viewer.behind_streams.saturating_sub(1);
            }
        }
    }

    /// The next events, waiting for some.
    pub async fn next_batch(&mut self) -> Vec<Event> {
        loop {
            match self.queue.pull().await {
                Pulled::Batch(batch) => {
                    for event in &batch {
                        self.track(event);
                    }
                    return batch;
                }
                Pulled::Overflowed => {
                    self.catch_up();
                    let inner = Arc::clone(&self.inner);
                    let mut state = inner.state();
                    let supports = self.source.cursor().supports_sequence_state;
                    let snapshot = state.sessions.get(&self.key).map(|s| s.snapshot(supports));
                    self.subscribe(&mut state, snapshot);
                }
            }
        }
    }

    /// Notes what was handed to the client. Output the queue dropped stays
    /// undelivered, and its queries are sent again after the next snapshot.
    fn track(&mut self, event: &Event) {
        if let Some(snapshotted) = self.snapshotted.take() {
            self.delivered = Some(snapshotted);
        }
        let of_snapshot = |snapshot: &TerminalSessionSnapshot| {
            Some(Delivered {
                sequence: snapshot.sequence??,
                generation: Some(snapshot.session_generation.clone()??.into_string()),
            })
        };
        let sequence = |sequence: &Option<Option<u64>>| sequence.flatten();
        let seen = match event {
            Event::Snapshot(e) => {
                let next = of_snapshot(&e.snapshot);
                self.snapshot_seen(next);
                None
            }
            Event::Restarted(e) => {
                let next = of_snapshot(&e.snapshot);
                self.snapshot_seen(next);
                None
            }
            Event::Cleared(e) => {
                self.delivered = sequence(&e.sequence).map(|sequence| Delivered {
                    sequence,
                    generation: None,
                });
                None
            }
            Event::Closed(_) => {
                self.delivered = None;
                None
            }
            Event::Output(e) => sequence(&e.sequence),
            Event::Exited(e) => sequence(&e.sequence),
            Event::Error(e) => sequence(&e.sequence),
            Event::Activity(e) => sequence(&e.sequence),
        };
        if let (Some(delivered), Some(seen)) = (&mut self.delivered, seen) {
            delivered.sequence = delivered.sequence.max(seen);
        }
        let mut state = self.inner.state();
        if let Some(viewer) = state.viewer(&self.key, &self.viewer) {
            viewer.delivered.clone_from(&self.delivered);
        }
    }

    fn snapshot_seen(&mut self, next: Option<Delivered>) {
        let resends = next.as_ref().is_some_and(|next| {
            self.delivered.as_ref().is_some_and(|delivered| {
                delivered.generation.is_none() || delivered.generation == next.generation
            })
        });
        if resends {
            self.snapshotted = next;
        } else {
            self.delivered = next;
        }
    }
}

impl Drop for OutputStream {
    fn drop(&mut self) {
        self.catch_up();
        let left = {
            let mut state = self.inner.state();
            state.listeners.remove(&self.listener);
            state.release_viewer(&self.key, &self.viewer)
        };
        let runtime = tokio::runtime::Handle::try_current();
        if let (true, Ok(runtime)) = (left, runtime) {
            let inner = Arc::clone(&self.inner);
            let key = self.key.clone();
            runtime.spawn(async move {
                let _thread = inner.locks.lock(key.0.clone()).await;
                let mut state = inner.state();
                if let Err(error) = inner.apply_shared_grid(&mut state, &key) {
                    tracing::warn!(%error, "could not grow a terminal");
                }
            });
        }
    }
}

impl Terminals {
    fn stream(&self, key: Key, viewer: &str, source: Source) -> OutputStream {
        let inner = Arc::clone(&self.0);
        let grid = match &source {
            Source::Attach(request) => request.cols.zip(request.rows),
            Source::Observe(_) => None,
        };
        inner.state().retain_viewer(&key, viewer, grid);
        let queue = Arc::new(OutputQueue::new(
            Arc::clone(&inner.env.clock),
            MAX_QUEUED_BYTES,
        ));
        OutputStream {
            inner,
            key,
            viewer: viewer.to_owned(),
            source,
            queue,
            listener: 0,
            behind: Arc::default(),
            delivered: None,
            snapshotted: None,
        }
    }

    /// Follows a terminal as a viewer of it, opening it if needed. `viewer`
    /// names the client: its streams share one size and one set of replies.
    pub async fn attach(
        &self,
        request: AttachRequest,
        viewer: &str,
    ) -> Result<OutputStream, TerminalError> {
        let key = (request.thread_id.clone(), request.terminal_id.clone());
        let source = Source::Attach(Box::new(request.clone()));
        let mut stream = self.stream(key.clone(), viewer, source);
        let inner = Arc::clone(&self.0);
        detached(&self.0.tasks, async move {
            let _thread = inner.locks.lock(key.0.clone()).await;
            let opened = inner.open_for_attach(&request).await?;
            let mut state = inner.state();
            let snapshot = state.sessions.get(&key).filter(|_| opened);
            let snapshot = snapshot.map(|session| session.snapshot_for(&request.cursor));
            stream.subscribe(&mut state, snapshot);
            drop(state);
            Ok(stream)
        })
        .await
    }

    /// Follows a terminal that exists without sizing it.
    pub async fn observe(
        &self,
        request: ObserveRequest,
        viewer: &str,
    ) -> Result<OutputStream, TerminalError> {
        let key = (request.thread_id.clone(), request.terminal_id.clone());
        let cursor = request.cursor.clone();
        let mut stream = self.stream(key.clone(), viewer, Source::Observe(request));
        let _thread = self.0.locks.lock(key.0.clone()).await;
        let mut state = self.0.state();
        let snapshot = state.require(&key)?.snapshot_for(&cursor);
        stream.subscribe(&mut state, Some(snapshot));
        drop(state);
        Ok(stream)
    }

    /// Sizes a terminal. A viewer sets its own size, and the smallest of all
    /// applies; a caller that is not one cannot override those that are.
    pub async fn resize(
        &self,
        thread_id: &str,
        terminal_id: &str,
        (cols, rows): (u16, u16),
        viewer: Option<&str>,
    ) -> Result<(), TerminalError> {
        let inner = &self.0;
        let _thread = inner.locks.lock(thread_id.to_owned()).await;
        let key = (thread_id.to_owned(), terminal_id.to_owned());
        let mut state = inner.state();
        if let Some(viewer) = viewer.and_then(|id| state.viewer(&key, id)) {
            viewer.grid = Some((cols, rows));
            return inner.apply_shared_grid(&mut state, &key);
        }
        if state.shared_grid(&key).is_some() {
            return Ok(());
        }
        inner.resize_to(&mut state, &key, cols, rows)
    }
}
