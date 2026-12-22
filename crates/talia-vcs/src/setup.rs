//! How far the worktree of each new thread is, as clients follow it, and which
//! threads have to wait for one (`project/WorktreeSetupTracker.ts`).
//!
//! A text that is too long is cut at a character; upstream cuts at a grapheme.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use talia_app::{RpcError, RpcSink};
use talia_contracts_rpc::{
    WorktreeSetupPhase as Phase, WorktreeSetupSnapshot as Snapshot, WorktreeSetupStage as Stage,
    WorktreeSetupStageId as StageId, WorktreeSetupStageStatus as Status,
    WorktreeSetupSubscribeInput,
};
use talia_kernel::{Env, WorkspaceHold};
use talia_model::ThreadId;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::rpc::encode;

/// How long a finished setup stays visible.
const RETENTION: Duration = Duration::from_secs(30);
const DETAIL_LIMIT: usize = 200;
const ERROR_LIMIT: usize = 1000;

const STAGES: [StageId; 5] = [
    StageId::Fetch,
    StageId::Checkout,
    StageId::Submodules,
    StageId::SetupScript,
    StageId::Agent,
];

/// Cuts to `limit` UTF-16 units, the last of them an ellipsis.
fn clamp(text: &str, limit: usize) -> String {
    if text.encode_utf16().count() <= limit {
        return text.to_owned();
    }
    let mut length = 0;
    let mut kept: String = text
        .chars()
        .take_while(|c| {
            length += c.len_utf16();
            length < limit
        })
        .collect();
    kept.push('…');
    kept
}

/// Who may cancel an attempt, and when that is done.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cancel {
    pub asked: CancellationToken,
    /// The attempt has cleaned up and is gone.
    pub ended: CancellationToken,
}

struct Tracked {
    snapshot: watch::Sender<Option<Snapshot>>,
    /// Absent once nobody can cancel any more.
    cancel: Option<Cancel>,
}

impl Default for Tracked {
    fn default() -> Self {
        Self {
            snapshot: watch::Sender::new(None),
            cancel: None,
        }
    }
}

#[derive(Default)]
struct State {
    setups: HashMap<ThreadId, Tracked>,
    holds: HashMap<ThreadId, (usize, CancellationToken)>,
    failures: HashMap<ThreadId, String>,
}

#[derive(Clone)]
pub(crate) struct Setups {
    env: Env,
    state: Arc<Mutex<State>>,
}

pub(crate) struct Begin {
    pub branch: Option<String>,
    pub base_ref: String,
    pub project_check_started_at: Option<String>,
    pub cancel: Cancel,
}

impl Setups {
    pub fn new(env: Env) -> Self {
        Self {
            env,
            state: Arc::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> String {
        self.env.now().to_string()
    }

    pub fn begin(&self, thread: &ThreadId, begin: Begin) {
        let started_at = self.now();
        let pending = |id| Stage {
            id,
            status: Status::Pending,
            started_at: None,
            ended_at: None,
            percent: None,
            detail: None,
            tail: Vec::new(),
        };
        let mut stages: Vec<Stage> = STAGES.map(pending).into();
        if let Some(checked) = &begin.project_check_started_at {
            stages.insert(
                0,
                Stage {
                    status: Status::Done,
                    started_at: Some(checked.clone()),
                    ended_at: Some(started_at.clone()),
                    ..pending(StageId::CheckProject)
                },
            );
        }
        let attempt = self.env.uuids.v4();
        let mut state = self.state();
        let tracked = state.setups.entry(thread.clone()).or_default();
        tracked.cancel = Some(begin.cancel);
        // The numbers go on, so that those who follow already take this one.
        let last = tracked.snapshot.borrow().as_ref().map(|old| old.sequence);
        tracked.snapshot.send_replace(Some(Snapshot {
            thread_id: thread.clone(),
            phase: Phase::Running,
            started_at: begin.project_check_started_at.unwrap_or(started_at),
            ended_at: None,
            branch: begin.branch.and_then(|name| name.try_into().ok()),
            base_ref: begin.base_ref.try_into().ok(),
            worktree_path: None,
            setup_script: None,
            stages,
            error: None,
            sequence: last.map_or(0, |last| last + 1),
            attempt_id: attempt.try_into().ok(),
        }));
    }

    pub fn update(&self, thread: &ThreadId, change: impl FnOnce(&mut Snapshot)) {
        if let Some(tracked) = self.state().setups.get(thread) {
            tracked.snapshot.send_if_modified(|snapshot| {
                let Some(snapshot) = snapshot else {
                    return false;
                };
                change(snapshot);
                snapshot.sequence += 1;
                true
            });
        }
    }

    fn stage(&self, thread: &ThreadId, id: StageId, change: impl FnOnce(&mut Stage)) {
        self.update(thread, |snapshot| {
            if let Some(stage) = snapshot.stages.iter_mut().find(|stage| stage.id == id) {
                change(stage);
            }
        });
    }

    pub fn percent(&self, thread: &ThreadId, id: StageId, percent: u64) {
        self.stage(thread, id, |stage| stage.percent = Some(percent));
    }

    pub fn detail(&self, thread: &ThreadId, id: StageId, detail: &str) {
        self.stage(thread, id, |stage| {
            stage.detail = Some(clamp(detail, DETAIL_LIMIT));
        });
    }

    /// Without a detail the stage keeps the one it has.
    pub fn status(&self, thread: &ThreadId, id: StageId, status: Status, detail: Option<&str>) {
        let now = self.now();
        self.stage(thread, id, |stage| {
            stage.status = status;
            stage.started_at.get_or_insert_with(|| now.clone());
            stage.ended_at = match status {
                Status::Running => None,
                _ => Some(stage.ended_at.take().unwrap_or(now)),
            };
            if let Some(detail) = detail {
                stage.detail = Some(clamp(detail, DETAIL_LIMIT));
            }
        });
    }

    /// From here on a client's cancel is refused.
    pub fn mark_uncancellable(&self, thread: &ThreadId) {
        if let Some(tracked) = self.state().setups.get_mut(thread) {
            tracked.cancel = None;
        }
    }

    pub fn finish(&self, thread: &ThreadId, phase: Phase, error: Option<&str>) {
        let now = self.now();
        let mut attempt = None;
        self.mark_uncancellable(thread);
        self.update(thread, |snapshot| {
            snapshot.phase = phase;
            snapshot.ended_at = Some(now.clone());
            snapshot.error = error.map(|error| clamp(error, ERROR_LIMIT));
            for stage in &mut snapshot.stages {
                if stage.status == Status::Running {
                    stage.status = match phase {
                        Phase::Done => Status::Done,
                        Phase::Cancelled => Status::Skipped,
                        _ => Status::Failed,
                    };
                    stage.ended_at = Some(now.clone());
                }
            }
            attempt = Some(snapshot.attempt_id.clone());
        });
        let Some(attempt) = attempt else { return };
        let retention = self.env.clock.sleep(RETENTION);
        let (setups, thread) = (self.clone(), thread.clone());
        tokio::spawn(async move {
            retention.await;
            setups.forget(&thread, |snapshot| snapshot.attempt_id == attempt);
        });
    }

    fn forget(&self, thread: &ThreadId, is_it: impl FnOnce(&Snapshot) -> bool) {
        let mut state = self.state();
        let Some(tracked) = state.setups.get(thread) else {
            return;
        };
        tracked.snapshot.send_if_modified(|snapshot| {
            let gone = snapshot.as_ref().is_some_and(is_it);
            if gone {
                *snapshot = None;
            }
            gone
        });
        drop_unused(&mut state, thread);
    }

    /// Answers once the attempt has cleaned up. False when there is nothing to
    /// cancel, or no more.
    pub async fn cancel(&self, thread: &ThreadId) -> bool {
        let cancel = {
            let state = self.state();
            state.setups.get(thread).and_then(|it| it.cancel.clone())
        };
        let Some(cancel) = cancel else {
            return false;
        };
        cancel.asked.cancel();
        cancel.ended.cancelled().await;
        true
    }

    /// The setup of a thread now, and each time it changed. A slow client gets
    /// only the newest.
    pub async fn stream(
        &self,
        input: &WorktreeSetupSubscribeInput,
        sink: &mut dyn RpcSink,
    ) -> Result<(), RpcError> {
        let mut follower = Follower {
            setups: self,
            thread: &input.thread_id,
            receiver: Some({
                let mut state = self.state();
                let tracked = state.setups.entry(input.thread_id.clone()).or_default();
                tracked.snapshot.subscribe()
            }),
        };
        let Some(receiver) = follower.receiver.as_mut() else {
            return Ok(());
        };
        loop {
            let mut snapshot = receiver.borrow_and_update().clone();
            if input.include_project_check != Some(true)
                && let Some(snapshot) = &mut snapshot
            {
                snapshot
                    .stages
                    .retain(|stage| stage.id != StageId::CheckProject);
            }
            if sink.send(vec![encode(snapshot)?]).await.is_err()
                || receiver.changed().await.is_err()
            {
                return Ok(());
            }
        }
    }

    pub fn hold(&self, thread: &ThreadId) -> WorkspaceHold {
        let mut state = self.state();
        state.failures.remove(thread);
        state.holds.entry(thread.clone()).or_default().0 += 1;
        let (setups, thread) = (self.clone(), thread.clone());
        WorkspaceHold(Some(Box::new(move || {
            let mut state = setups.state();
            let Some((count, released)) = state.holds.get_mut(&thread) else {
                return;
            };
            *count -= 1;
            if *count == 0 {
                released.cancel();
                state.holds.remove(&thread);
            }
        })))
    }

    pub fn is_held(&self, thread: &ThreadId) -> bool {
        self.state().holds.contains_key(thread)
    }

    pub async fn released(&self, thread: &ThreadId) {
        let released = {
            let state = self.state();
            state.holds.get(thread).map(|(_, it)| it.clone())
        };
        if let Some(released) = released {
            released.cancelled().await;
        }
    }

    pub fn fail(&self, thread: &ThreadId, detail: &str) {
        self.state()
            .failures
            .insert(thread.clone(), detail.to_owned());
    }

    pub fn failure(&self, thread: &ThreadId) -> Option<String> {
        self.state().failures.get(thread).cloned()
    }
}

/// Forgets a thread that has no setup and that nobody follows.
fn drop_unused(state: &mut State, thread: &ThreadId) {
    let unused = state.setups.get(thread).is_some_and(|tracked| {
        tracked.snapshot.receiver_count() == 0 && tracked.snapshot.borrow().is_none()
    });
    if unused {
        state.setups.remove(thread);
    }
}

struct Follower<'a> {
    setups: &'a Setups,
    thread: &'a ThreadId,
    receiver: Option<watch::Receiver<Option<Snapshot>>>,
}

impl Drop for Follower<'_> {
    fn drop(&mut self) {
        self.receiver = None;
        drop_unused(&mut self.setups.state(), self.thread);
    }
}

#[cfg(test)]
mod tests {
    use super::clamp;

    #[test]
    fn a_long_text_ends_with_an_ellipsis() {
        assert_eq!(clamp("abcd", 4), "abcd");
        assert_eq!(clamp("abcde", 4), "abc…");
        assert_eq!(clamp("ab😀de", 4), "ab…");
    }
}
