//! What an instance shows of its account: what is left of it and whose it is
//! (`refreshUsage` and `denyUsage` of `AntigravityProvider.ts`).
//!
//! A reading starts `agy` and can take half a minute, so no check of the
//! provider list waits for one: it shows what the last one found, and the list
//! is told when the next one ends.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use talia_app::Want;
use talia_kernel::ProviderSnapshots;
use talia_model::ProviderInstanceId;
use talia_prims::{DateTimeUtc, js};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::catalog::Catalog;
use crate::usage_probe::{self, Last, Login, Probe};

/// A check reads again only after this long.
const AGAIN_AFTER_MS: i64 = 5 * 60_000;

/// The `agy` that sessions run, and its version.
pub(crate) type Program = (PathBuf, Option<String>);

/// The readings that run. Each holds a copy of a login, so none is dropped
/// where it stands: it is told to end, and ends `agy` and removes its folder.
#[derive(Default)]
pub(crate) struct Readings {
    stop: CancellationToken,
    tasks: TaskTracker,
    instances: Mutex<HashMap<String, CancellationToken>>,
}

impl Readings {
    /// Ends the readings of an instance as it was: its settings changed, and
    /// with them perhaps the access to its login. The token stops the new ones.
    fn renew(&self, instance: &str) -> CancellationToken {
        let token = self.stop.child_token();
        let mut instances = self
            .instances
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(before) = instances.insert(instance.to_owned(), token.clone()) {
            before.cancel();
        }
        token
    }

    /// The server stops: ends all and waits until nothing is left of them.
    pub async fn stop(&self) {
        self.stop.cancel();
        self.tasks.close();
        self.tasks.wait().await;
    }

    /// Removes what a server that was killed during a reading left in the
    /// profiles below `state`.
    pub fn sweep(state: &Path) {
        let Ok(profiles) = std::fs::read_dir(state.join("providers/antigravity")) else {
            return;
        };
        for profile in profiles.flatten() {
            match std::fs::remove_dir_all(profile.path().join(usage_probe::HOMES)) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!(%error, "could not remove a copy of the Antigravity login");
                }
                _ => {}
            }
        }
    }
}

/// The reading that runs.
struct Running {
    stop: CancellationToken,
    /// Cancelled once the reading has ended.
    done: CancellationToken,
}

#[derive(Default)]
struct State {
    /// `usageLimits` as last found.
    limits: Option<Value>,
    email: Option<String>,
    last: Option<Login>,
    /// When a reading was last asked for.
    began_at: Option<i64>,
    /// [`Catalog::logins`] when this was found out.
    logins: u64,
    running: Option<Running>,
}

impl State {
    /// Forgets what was found and ends a reading that runs.
    fn reset(&mut self) {
        if let Some(running) = self.running.take() {
            running.stop.cancel();
        }
        *self = Self {
            logins: self.logins,
            ..Self::default()
        };
    }
}

pub(crate) struct Account {
    pub id: String,
    pub probe: Probe,
    pub catalog: Arc<Catalog>,
    pub snapshots: Want<dyn ProviderSnapshots>,
    readings: Arc<Readings>,
    /// Stops the readings of this instance with these settings.
    stop: CancellationToken,
    state: Mutex<State>,
}

/// What a check shows.
#[derive(Default)]
pub(crate) struct Shown {
    pub limits: Option<Value>,
    pub email: Option<String>,
}

fn has_windows(limits: Option<&Value>) -> bool {
    limits.is_some_and(|limits| {
        limits["windows"]
            .as_array()
            .is_some_and(|it| !it.is_empty())
    })
}

/// `resolveUsageLimitsAfterProbe`: a reading that failed does not take away
/// what an earlier one found.
fn after_probe(published: Option<Value>, probed: Value) -> Value {
    match published {
        Some(published)
            if published.get("unavailable").is_none()
                && probed["unavailable"]["reason"] == "probeFailed" =>
        {
            published
        }
        _ => probed,
    }
}

impl Account {
    pub fn new(
        id: String,
        probe: Probe,
        catalog: Arc<Catalog>,
        snapshots: Want<dyn ProviderSnapshots>,
        readings: Arc<Readings>,
    ) -> Arc<Self> {
        let stop = readings.renew(&id);
        Arc::new(Self {
            id,
            probe,
            catalog,
            snapshots,
            readings,
            stop,
            state: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The state, emptied if another login has taken the place of its own.
    fn current(&self) -> MutexGuard<'_, State> {
        let logins = self.catalog.logins();
        let mut state = self.lock();
        if state.logins != logins {
            self.reset(&mut state);
            state.logins = logins;
        }
        state
    }

    /// `resetUsage`
    fn reset(&self, state: &mut State) {
        state.reset();
        usage_probe::remove_old_copy(&self.probe.instance);
    }

    fn now(&self) -> String {
        let millis = self.probe.clock.now_millis();
        DateTimeUtc::from_millis(millis).map_or_else(String::new, DateTimeUtc::format_iso)
    }

    /// No access: nothing of the login is read, and nothing of it is shown.
    fn deny(&self) -> Value {
        let now = self.now();
        let mut state = self.current();
        let denied = state
            .limits
            .take()
            .filter(|limits| limits["needsUsageAccess"] == true);
        self.reset(&mut state);
        let denied = denied
            .unwrap_or_else(|| json!({"checkedAt": now, "windows": [], "needsUsageAccess": true}));
        state.limits = Some(denied.clone());
        denied
    }

    /// What a check of the instance shows. `program`: given when `agy` did
    /// answer the check, so that a reading can follow if one is due.
    pub fn check(self: &Arc<Self>, program: Option<Program>) -> Shown {
        if program.is_some() && !self.probe.instance.may_read_usage() {
            let limits = Some(self.deny());
            return Shown {
                limits,
                email: None,
            };
        }
        if program.is_none() {
            let state = self.current();
            return Shown {
                limits: state.limits.clone(),
                email: state.email.clone(),
            };
        }
        let now = self.probe.clock.now_millis();
        let mut state = self.current();
        let email = usage_probe::account_email(&self.probe.instance, state.last.as_ref());
        // The windows of another account are never shown under this address.
        let other = state.email.as_deref().map(js::to_lower_case)
            != email.as_deref().map(js::to_lower_case)
            && (state.email.is_some() || has_windows(state.limits.as_ref()));
        if other {
            self.reset(&mut state);
        }
        state.email = email;
        if state.began_at.is_none_or(|at| now - at >= AGAIN_AFTER_MS) {
            self.start(&mut state, program);
        }
        Shown {
            limits: state.limits.clone(),
            email: state.email.clone(),
        }
    }

    /// Starts a reading, unless one runs. What it returns is cancelled once
    /// the reading has ended.
    fn start(self: &Arc<Self>, state: &mut State, program: Option<Program>) -> CancellationToken {
        state.began_at = Some(self.probe.clock.now_millis());
        if let Some(running) = &state.running
            && !running.done.is_cancelled()
        {
            return running.done.clone();
        }
        let stop = self.stop.child_token();
        let done = CancellationToken::new();
        let (account, logins) = (Arc::clone(self), state.logins);
        let (stopped, ended) = (stop.clone(), done.clone().drop_guard());
        self.readings.tasks.spawn(async move {
            let _ended = ended;
            account.read(program, logins, &stopped).await;
        });
        state.running = Some(Running {
            stop,
            done: done.clone(),
        });
        done
    }

    /// Reads and tells the list. `logins`: [`Catalog::logins`] at its start.
    async fn read(&self, program: Option<Program>, logins: u64, stop: &CancellationToken) {
        let now = self.now();
        let answer = self.probe.read(program.as_ref(), &now, stop).await;
        {
            let mut state = self.current();
            // Given up, or a sign-in or a sign-out came between.
            if stop.is_cancelled() || state.logins != logins {
                return;
            }
            match answer.login {
                Last::Keep => {
                    let published = state.limits.take();
                    state.limits = Some(after_probe(published, answer.limits));
                }
                Last::Forget => {
                    state.last = None;
                    let published = state.limits.take();
                    state.limits = Some(after_probe(published, answer.limits));
                }
                Last::Read(login) => {
                    state.email.clone_from(&login.email);
                    state.last = Some(login);
                    state.limits = Some(answer.limits);
                }
            }
        }
        if let Some(snapshots) = self.snapshots.get()
            && let Ok(id) = ProviderInstanceId::new(self.id.as_str())
        {
            snapshots.restate(&id);
        }
    }

    /// The limits for somebody who asks for them again, with whose they are.
    pub async fn refresh(self: &Arc<Self>, program: Option<Program>) -> Value {
        if !self.probe.instance.may_read_usage() {
            return self.deny();
        }
        let ended = self.start(&mut self.current(), program);
        ended.cancelled().await;
        let state = self.current();
        let mut limits = state.limits.clone().unwrap_or_else(|| {
            let now = self.now();
            crate::usage_limits::unavailable(&now, "probeFailed", Some(crate::usage_limits::FAILED))
        });
        if let Some(email) = &state.email {
            let label = self.probe.instance.auth_label();
            limits["auth"] = json!({"email": email, "label": label});
        }
        limits
    }

    /// Lays what a reading found over an entry that was made before it ended.
    pub fn restate(&self, shown: &mut Value) {
        // An `agy` that is not there has no limits.
        if shown["installed"] == false {
            return;
        }
        let state = self.current();
        let Some(limits) = &state.limits else {
            return;
        };
        shown["usageLimits"] = limits.clone();
        let Some(auth) = shown["auth"].as_object_mut() else {
            return;
        };
        let signed_out = auth.get("status").is_some_and(|it| it == "unauthenticated");
        match &state.email {
            Some(email) if !signed_out => {
                auth.insert("email".to_owned(), json!(email));
            }
            _ => {
                auth.shift_remove("email");
            }
        }
    }

    pub fn stop(&self) {
        if let Some(running) = &self.lock().running {
            running.stop.cancel();
        }
    }
}
