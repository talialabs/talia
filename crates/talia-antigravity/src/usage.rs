//! What an instance shows of its account: what is left of it and whose it is
//! (`refreshUsage` and `denyUsage` of `AntigravityProvider.ts`).
//!
//! A reading starts `agy` and can take half a minute, so no check of the
//! provider list waits for one: it shows what the last one found, and the list
//! is told when the next one ends.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use talia_app::Want;
use talia_kernel::ProviderSnapshots;
use talia_model::ProviderInstanceId;
use talia_prims::{DateTimeUtc, js};
use tokio::task::AbortHandle;

use crate::catalog::Catalog;
use crate::usage_probe::{self, Last, Login, Probe};

/// A check reads again only after this long.
const AGAIN_AFTER_MS: i64 = 5 * 60_000;

/// The `agy` that sessions run, and its version.
pub(crate) type Program = (PathBuf, Option<String>);

#[derive(Default)]
struct State {
    /// `usageLimits` as last found.
    limits: Option<Value>,
    email: Option<String>,
    last: Option<Login>,
    /// When the last reading of a check began.
    began_at: Option<i64>,
    /// [`Catalog::logins`] when this was found out.
    logins: u64,
    /// How many readings have ended.
    readings: u64,
    running: Option<AbortHandle>,
}

impl State {
    /// Forgets what was found and ends a reading that runs.
    fn reset(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
        *self = Self {
            logins: self.logins,
            readings: self.readings,
            ..Self::default()
        };
    }
}

pub(crate) struct Account {
    pub id: String,
    pub probe: Probe,
    pub catalog: Arc<Catalog>,
    pub snapshots: Want<dyn ProviderSnapshots>,
    state: Mutex<State>,
    /// One reading at a time.
    reading: tokio::sync::Mutex<()>,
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
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            probe,
            catalog,
            snapshots,
            state: Mutex::default(),
            reading: tokio::sync::Mutex::default(),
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
            state.reset();
            state.logins = logins;
        }
        state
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
        state.reset();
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
            state.reset();
        }
        state.email = email;
        let due = state.began_at.is_none_or(|at| now - at >= AGAIN_AFTER_MS);
        let running = state.running.as_ref().is_some_and(|it| !it.is_finished());
        if due && !running {
            state.began_at = Some(now);
            let account = Arc::clone(self);
            let task = tokio::spawn(async move { account.read(program).await });
            state.running = Some(task.abort_handle());
        }
        Shown {
            limits: state.limits.clone(),
            email: state.email.clone(),
        }
    }

    /// Reads now, or waits for the reading that runs, and tells the list.
    async fn read(&self, program: Option<Program>) {
        let seen = self.lock().readings;
        let _reading = self.reading.lock().await;
        if self.lock().readings != seen {
            return;
        }
        let logins = self.current().logins;
        let now = self.now();
        let answer = self.probe.read(program.as_ref(), &now).await;
        {
            let mut state = self.current();
            // A sign-in or a sign-out came between.
            if state.logins != logins {
                return;
            }
            state.readings += 1;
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
    pub async fn refresh(&self, program: Option<Program>) -> Value {
        if !self.probe.instance.may_read_usage() {
            return self.deny();
        }
        self.read(program).await;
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
            running.abort();
        }
    }
}
