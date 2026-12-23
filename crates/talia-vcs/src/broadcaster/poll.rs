//! The loop that keeps a followed folder's remote part up to date: a first read
//! at once, then a fetch at the interval of the settings, less often while
//! nothing changes and after failures.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use talia_git::refresh::{DEFAULT_FETCH_INTERVAL, RemotePoll};

use super::state::Poller;
use super::{Inner, RemoteRefresh};

struct PollLoop {
    inner: Arc<Inner>,
    cwd: String,
    /// Whether the first read is still missing.
    first: bool,
    poll: RemotePoll,
    /// What had been published when the loop began.
    activity_before: u64,
    inputs: Option<String>,
}

impl PollLoop {
    fn activity(&self) -> u64 {
        self.inner
            .state()
            .folder(&self.cwd)
            .activity
            .saturating_sub(self.activity_before)
    }

    /// One turn. Returns how long to wait for the next.
    async fn turn(&mut self) -> Duration {
        let configured = self.inner.policy.fetch_interval();
        let interval = if configured.is_zero() {
            DEFAULT_FETCH_INTERVAL
        } else {
            configured
        };
        if configured.is_zero() && !self.first {
            return interval;
        }
        let due = self.poll.tick(interval, self.activity());
        if !due && !self.first {
            return interval;
        }
        let demand = {
            let state = self.inner.state();
            let poller = state
                .folders
                .get(&self.cwd)
                .and_then(|folder| folder.poller.as_ref());
            poller.map_or_else(Vec::new, |poller| poller.demand.keys().cloned().collect())
        };
        // Nobody looks, or the device asks for rest. The ticks went on, so the
        // first one after it is due.
        if !self.first
            && !demand
                .iter()
                .any(|folder| self.inner.policy.may_poll(folder))
        {
            return interval;
        }
        let refresh = RemoteRefresh {
            refresh_upstream: !configured.is_zero(),
            demand,
            inputs: Some(&mut self.inputs),
        };
        let refreshed = self.inner.refresh_remote(&self.cwd, refresh).await;
        let activity = self.activity();
        match refreshed {
            Ok(()) => {
                self.first = false;
                self.poll.succeeded(activity);
                interval
            }
            Err(error) => {
                let wait = self.poll.failed(interval, activity);
                tracing::warn!(
                    %error,
                    next_seconds = wait.as_secs(),
                    "could not read how far a branch is from its upstream"
                );
                wait
            }
        }
    }

    async fn run(mut self) {
        if !self.first {
            let configured = self.inner.policy.fetch_interval();
            let interval = if configured.is_zero() {
                DEFAULT_FETCH_INTERVAL
            } else {
                configured
            };
            self.inner.clock.sleep(interval).await;
        }
        self.activity_before = self.inner.state().folder(&self.cwd).activity;
        loop {
            let wait = self.turn().await;
            self.inner.clock.sleep(wait).await;
        }
    }
}

/// One subscriber's share of the folder's poller.
pub(super) struct PollerHold {
    inner: Arc<Inner>,
    cwd: String,
    as_named: String,
}

impl Inner {
    /// Polls `cwd` until the last hold is dropped. `first` reads at once.
    pub(super) fn hold_poller(
        self: &Arc<Self>,
        cwd: &str,
        as_named: &str,
        first: bool,
    ) -> PollerHold {
        let mut state = self.state();
        let folder = state.folder(cwd);
        let poller = folder.poller.get_or_insert_with(|| {
            let looping = PollLoop {
                inner: Arc::clone(self),
                cwd: cwd.to_owned(),
                first,
                poll: RemotePoll::default(),
                activity_before: 0,
                inputs: None,
            };
            Poller {
                count: 0,
                demand: HashMap::new(),
                task: tokio::spawn(looping.run()).abort_handle(),
            }
        });
        poller.count += 1;
        *poller.demand.entry(as_named.to_owned()).or_default() += 1;
        PollerHold {
            inner: Arc::clone(self),
            cwd: cwd.to_owned(),
            as_named: as_named.to_owned(),
        }
    }
}

impl Drop for PollerHold {
    fn drop(&mut self) {
        let mut state = self.inner.state();
        let Some(folder) = state.folders.get_mut(&self.cwd) else {
            return;
        };
        let Some(poller) = &mut folder.poller else {
            return;
        };
        poller.count -= 1;
        if let Some(count) = poller.demand.get_mut(&self.as_named) {
            *count -= 1;
            if *count == 0 {
                poller.demand.remove(&self.as_named);
            }
        }
        if poller.count == 0 {
            poller.task.abort();
            folder.poller = None;
        }
        state.trim();
    }
}
