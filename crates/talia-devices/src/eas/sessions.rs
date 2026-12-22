//! Starting and ending the sessions of one Expo host, which bill the account
//! until they stop. Every way a session ends is here: on shutdown, on a stop of
//! the host, after a start that failed, was given up or has an unknown outcome,
//! on its limits, and left over from a server that is gone. Nothing that was not
//! recorded first, under a name of its own, is ever stopped.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::stream::{self, StreamExt as _};
use serde_json::Value;
use talia_contracts::EasDeviceHostConfig;
use talia_kernel::SecretReader;
use talia_prims::{Clock, UuidSource, timeout};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::ledger::{Entry, Ledger};
use super::project::find_project_id;
use crate::accounts::required;
use crate::agent_target::config_path;
use crate::env::HostEnv;
use crate::error::{BootReason, DeviceError, defect};
use crate::expo::{self, Api, ApiError, Credential, NewSession};
use crate::host::{HostDevice, OpenContext};
use crate::http::Http;
use crate::model::Platform;
use crate::toolchain::Tool;

const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// How stale a running session's status may get before listing rechecks it.
const STATUS_TTL: i64 = 15_000;
/// Expo's own CLI waits this long once a worker picks the session up.
const START_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(20);
/// How often listing looks for recorded sessions this host no longer tracks.
const REAP_INTERVAL: i64 = 60_000;
/// Expo's ready queue is unbounded despite its 115-minute session limit and
/// five-minute cleanup. Unlisted sessions stop counting after this lifetime;
/// their records go once confirmed not running or after a day unconfirmed.
const RECORD_LIFETIME: f64 = 180.0 * 60_000.0;
const RECORD_MAX_AGE: f64 = 24.0 * 60.0 * 60_000.0;
/// Expo lists a session it made within seconds; a create with an unknown outcome
/// stops counting against the limit once it has had this long.
const UNCERTAIN_CREATE: f64 = 5.0 * 60_000.0;
/// One failed request during a minutes-long start does not end the start.
const RETRIES: u32 = 3;
const RETRY_AFTER: Duration = Duration::from_secs(2);

/// What a host takes from the server.
#[derive(Clone)]
pub(crate) struct EasContext {
    pub(crate) env: HostEnv,
    pub(crate) state_dir: std::path::PathBuf,
    pub(crate) http: Http,
    /// Expo's API, which tests replace with a server of their own.
    pub(crate) api_url: String,
    pub(crate) uuids: Arc<dyn UuidSource>,
    pub(crate) clock: Arc<dyn Clock>,
    /// For a token the settings keep in a secret provider.
    pub(crate) secrets: Option<Arc<dyn SecretReader>>,
}

/// What differs between the two platforms: each session's preview host serves
/// serve-sim at its root and serve-emu under its vendor prefix.
pub(super) struct Kind {
    pub(super) name: &'static str,
    pub(super) hub_prefix: &'static str,
    pub(super) preview_prefix: &'static str,
    pub(super) protocol: &'static str,
    /// The field of the preview's `/api` that names its device.
    id_field: &'static str,
}

pub(super) const fn kind(platform: Platform) -> Kind {
    match platform {
        Platform::Ios => Kind {
            name: "iPhone (Expo Simulator)",
            hub_prefix: "/vendor/serve-sim",
            preview_prefix: "",
            protocol: "serve-sim",
            id_field: "device",
        },
        Platform::Android => Kind {
            name: "Android (Expo Simulator)",
            hub_prefix: "/vendor/serve-emu",
            preview_prefix: "/vendor/serve-emu",
            protocol: "serve-emu",
            id_field: "serial",
        },
    }
}

/// A session this host runs.
pub(super) struct Running {
    /// Expo's session id, which is also the device id: every Expo simulator
    /// reports the same id of its own.
    pub(super) session_id: String,
    name: String,
    pub(super) platform: Platform,
    pub(super) remote_device_id: String,
    pub(super) preview_origin: String,
    pub(super) preview_token: String,
    pub(super) agent: expo::Endpoint,
    /// Set once a stop has been asked for that Expo has not confirmed.
    stopping: AtomicBool,
}

#[derive(Default)]
struct State {
    /// In the order they started.
    sessions: Vec<Arc<Running>>,
    checked_at: HashMap<String, i64>,
    /// Sessions this host owns that `sessions` does not hold: starts in
    /// progress, and sessions whose stop after a failed start failed too. Both
    /// count against the limit and are left alone by the sweep.
    starting: HashSet<String>,
    unresolved: Vec<(String, String)>,
    /// Creates whose outcome is unknown, and fresh records a previous server
    /// left: Expo may have made the session. It counts against the limit until
    /// found or until Expo would have listed it by now.
    uncertain: Vec<(Entry, f64)>,
    /// Bumped whenever the host stops its sessions, so that a start which
    /// finishes afterwards stops its own session.
    epoch: u64,
    /// The starts of this epoch, which a stop gives up and waits for.
    starts: (CancellationToken, TaskTracker),
    /// The sweep for recorded leftovers at the start.
    background: (CancellationToken, TaskTracker),
    reaped_at: i64,
    /// The host is going away for good.
    gone: bool,
}

pub(super) struct Sessions {
    pub(super) context: EasContext,
    pub(super) config: EasDeviceHostConfig,
    pub(super) id: String,
    pub(super) label: String,
    ledger: Ledger,
    state: Mutex<State>,
    /// One sweep at a time: two would stop the same session twice.
    reaping: tokio::sync::Mutex<()>,
    /// The last credential that could be read, for stopping.
    last: Mutex<Option<Arc<Credential>>>,
}

/// A place among the sessions, held while one starts.
struct Slot {
    sessions: Arc<Sessions>,
    name: String,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.sessions.state().starting.remove(&self.name);
    }
}

fn expo_cause(error: &ApiError, operation: &str) -> Value {
    defect("ExpoApiError", &error.message(operation))
}

impl Sessions {
    pub(super) fn new(context: EasContext, config: EasDeviceHostConfig) -> Arc<Self> {
        let id = config.id.to_string();
        let label = config.label.to_string();
        Arc::new(Self {
            ledger: Ledger::new(context.state_dir.clone(), &id, &label),
            context,
            config,
            id,
            label,
            state: Mutex::new(State::default()),
            reaping: tokio::sync::Mutex::new(()),
            last: Mutex::new(None),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> i64 {
        self.context.clock.now_millis()
    }

    fn api(&self) -> Api {
        Api {
            http: self.context.http.clone(),
            url: self.context.api_url.clone(),
            clock: self.context.clock.clone(),
        }
    }

    pub(super) fn unavailable(&self, reason: impl Into<String>) -> DeviceError {
        DeviceError::labelled(&self.id, &self.label, reason)
    }

    fn because(&self, reason: String, cause: Value) -> DeviceError {
        DeviceError::HostUnavailable {
            host_id: self.id.clone(),
            host_label: Some(self.label.clone()),
            reason,
            cause: Some(cause),
        }
    }

    fn stopped_while_starting(&self) -> DeviceError {
        self.unavailable(format!(
            "{} was stopped while the session started.",
            self.label
        ))
    }

    /// The credential the settings name. Every session bills the account behind
    /// it, so a named secret that cannot be read is refused rather than another
    /// login used in its place.
    pub(super) async fn credential(&self) -> Result<Arc<Credential>, DeviceError> {
        let saved = serde_json::to_value(&self.config.access_token).unwrap_or(Value::Null);
        let secrets = self.context.secrets.as_deref();
        let token = required(secrets, &saved).await.map_err(|reason| {
            let cause = defect("SettingsSecretUnresolvedError", &reason);
            self.because(reason, cause)
        })?;
        let credential = expo::resolve(&token, &self.context.env).map_err(|none| {
            let cause = defect(none.name, &none.message);
            self.because(none.message, cause)
        })?;
        let credential = Arc::new(credential);
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(credential.clone());
        Ok(credential)
    }

    /// Stopping a billed session must not depend on the secret still being
    /// readable; starting one must.
    pub(super) async fn credential_to_stop(&self) -> Result<Arc<Credential>, DeviceError> {
        match self.credential().await {
            Ok(credential) => Ok(credential),
            Err(error) => {
                let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
                last.clone().ok_or(error)
            }
        }
    }

    /// The session a device id names.
    pub(super) fn find(&self, device_id: &str) -> Option<Arc<Running>> {
        let state = self.state();
        let mut sessions = state.sessions.iter();
        sessions.find(|one| one.session_id == device_id).cloned()
    }

    pub(super) fn all(&self) -> Vec<Arc<Running>> {
        self.state().sessions.clone()
    }

    /// Lets go of a session Expo no longer runs, and of the file that holds the
    /// token of its daemon.
    fn forget(&self, session: &Running) {
        {
            let mut state = self.state();
            state
                .sessions
                .retain(|one| one.session_id != session.session_id);
            state.checked_at.remove(&session.session_id);
        }
        let agents = config_path(&self.context.state_dir, &self.id, Some(&session.session_id));
        let _ = std::fs::remove_file(agents);
    }

    fn unresolved_set(&self, name: &str, session_id: &str) {
        let mut state = self.state();
        match state.unresolved.iter_mut().find(|(one, _)| one == name) {
            Some(found) => session_id.clone_into(&mut found.1),
            None => state
                .unresolved
                .push((name.to_owned(), session_id.to_owned())),
        }
    }

    fn uncertain_set(&self, entry: Entry, until: f64) {
        let mut state = self.state();
        match state
            .uncertain
            .iter_mut()
            .find(|one| one.0.name == entry.name)
        {
            Some(found) => *found = (entry, until),
            None => state.uncertain.push((entry, until)),
        }
    }

    fn owned(&self) -> HashSet<String> {
        let state = self.state();
        let sessions = state.sessions.iter().map(|one| one.name.clone());
        let unresolved = state.unresolved.iter().map(|one| one.0.clone());
        sessions
            .chain(state.starting.iter().cloned())
            .chain(unresolved)
            .collect()
    }

    /// Stops a session and, once Expo confirms it, drops it from the record.
    async fn stop_session(
        &self,
        credential: &Credential,
        session_id: &str,
        name: &str,
    ) -> Result<(), ApiError> {
        match self.api().stop(credential, session_id).await {
            Ok(()) => {
                self.ledger.forget(name).await;
                Ok(())
            }
            Err(error) => {
                tracing::warn!(
                    session = %session_id,
                    error = %error.message("stop a simulator session"),
                    "could not stop Expo Simulators session"
                );
                Err(error)
            }
        }
    }

    /// Finds recorded sessions by name, so that one whose id never arrived is
    /// found too, and stops them. Returns the names found and the apps whose
    /// listing succeeded: a failed one rules nothing out.
    async fn stop_recorded(
        &self,
        credential: &Credential,
        entries: &[Entry],
    ) -> (HashSet<String>, HashSet<String>) {
        let mut apps: Vec<String> = Vec::new();
        for entry in entries {
            if !apps.contains(&entry.app_id) {
                apps.push(entry.app_id.clone());
            }
        }
        let looked = apps.into_iter().map(|app| async move {
            let active = match self.api().active_sessions(credential, &app).await {
                Ok(active) => active,
                Err(error) => {
                    let error = error.message("list simulator sessions");
                    tracing::warn!(%error, "could not look for recorded Expo Simulators sessions");
                    return None;
                }
            };
            let mut found = Vec::new();
            for entry in entries.iter().filter(|entry| entry.app_id == app) {
                let running = active
                    .iter()
                    .filter(|one| one.name.as_deref() == Some(entry.name.as_str()));
                for session in running {
                    found.push(entry.name.clone());
                    // Still running and billed: owned, counted, and retried by
                    // listing.
                    if self
                        .stop_session(credential, &session.id, &entry.name)
                        .await
                        .is_err()
                    {
                        self.unresolved_set(&entry.name, &session.id);
                    }
                }
            }
            Some((app, found))
        });
        let looked: Vec<_> = stream::iter(looked).buffer_unordered(4).collect().await;
        let mut found = HashSet::new();
        let mut listed = HashSet::new();
        for (app, names) in looked.into_iter().flatten() {
            listed.insert(app);
            found.extend(names);
        }
        (found, listed)
    }

    /// Retries the stop of a session whose stop failed. One Expo already ended is
    /// let go even if stopping it keeps failing.
    async fn retry_unresolved(&self, credential: &Credential, name: &str, session_id: &str) {
        if self
            .stop_session(credential, session_id, name)
            .await
            .is_err()
        {
            let current = self.api().session(credential, session_id).await;
            if !current.is_ok_and(|current| current.ended()) {
                return;
            }
            self.ledger.forget(name).await;
        }
        self.state().unresolved.retain(|one| one.0 != name);
    }

    async fn retry_all_unresolved(&self, credential: &Credential) {
        let unresolved = self.state().unresolved.clone();
        let retries = unresolved.into_iter().map(|(name, id)| async move {
            self.retry_unresolved(credential, &name, &id).await;
        });
        stream::iter(retries)
            .buffer_unordered(4)
            .collect::<Vec<()>>()
            .await;
    }

    /// Records a previous server left count against the limit until a sweep
    /// finds them (a fresh one until Expo would have listed it by now), so that
    /// a restart cannot start past it.
    pub(super) fn adopt_recorded(&self) {
        let now = self.now() as f64;
        let owned = self.owned();
        for entry in self.ledger.read().unwrap_or_default() {
            let until = (entry.recorded_at + UNCERTAIN_CREATE).max(now);
            // A refused create made nothing: its record is for the sweep only.
            if !owned.contains(&entry.name) && entry.refused != Some(true) {
                self.uncertain_set(entry, until);
            }
        }
    }

    /// Stops recorded sessions this host does not own: a previous server's, or a
    /// failed or uncertain start's.
    pub(super) async fn reap_leftovers(&self, credential: &Credential) {
        let _one = self.reaping.lock().await;
        if self.ledger.is_closed().await {
            return;
        }
        let now = self.now();
        self.state().reaped_at = now;
        let entries = match self.ledger.read() {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!(error = %error.message(), "could not stop recorded Expo Simulators sessions");
                return;
            }
        };
        let owned = self.owned();
        let leftovers: Vec<Entry> = entries
            .into_iter()
            .filter(|entry| !owned.contains(&entry.name))
            .collect();
        let (found, listed) = self.stop_recorded(credential, &leftovers).await;
        // Ages are those at the start of the sweep, as upstream's are.
        let now = now as f64;
        self.state().uncertain.retain(|(entry, until)| {
            !(found.contains(&entry.name) || (now >= *until && listed.contains(&entry.app_id)))
        });
        // Expo has ended these by now unless they waited in its queue: the slot
        // goes whatever the listing says (the app may be gone, or belong to
        // another account); the record goes once a listing confirms Expo does
        // not run it, or once no queue could have held it.
        for entry in &leftovers {
            let age = now - entry.recorded_at;
            if age > RECORD_LIFETIME {
                self.state()
                    .uncertain
                    .retain(|one| one.0.name != entry.name);
            }
            if found.contains(&entry.name) {
                continue;
            }
            if (age > RECORD_LIFETIME && listed.contains(&entry.app_id)) || age > RECORD_MAX_AGE {
                self.ledger.forget(&entry.name).await;
            }
        }
    }

    /// Expo ends sessions on its own at their run or idle limit; those stop
    /// being listed. A stop that failed earlier is retried, and recorded
    /// sessions nothing tracks are looked for now and then.
    pub(super) async fn drop_ended(&self) {
        if self.ledger.is_closed().await {
            return;
        }
        let now = self.now();
        let (stale, idle, reap) = {
            let mut state = self.state();
            let stale: Vec<Arc<Running>> = state
                .sessions
                .iter()
                .filter(|one| {
                    let checked = state.checked_at.get(&one.session_id).copied();
                    one.stopping.load(Ordering::SeqCst) || now - checked.unwrap_or(0) > STATUS_TTL
                })
                .cloned()
                .collect();
            let due = now - state.reaped_at > REAP_INTERVAL;
            let idle = state.unresolved.is_empty() && state.uncertain.is_empty();
            let reap = due || !state.uncertain.is_empty();
            if reap {
                state.reaped_at = now;
            }
            (stale, idle && !due, reap)
        };
        if stale.is_empty() && idle {
            return;
        }
        let Ok(credential) = self.credential_to_stop().await else {
            // Without one no sweep can look; a record Expo would have listed by
            // now still stops counting, so the limit is not held for ever.
            let now = now as f64;
            self.state().uncertain.retain(|(_, until)| now < *until);
            return;
        };
        self.retry_all_unresolved(&credential).await;
        let credential = &*credential;
        let checks = stale.into_iter().map(|session| async move {
            if session.stopping.load(Ordering::SeqCst)
                && self
                    .stop_session(credential, &session.session_id, &session.name)
                    .await
                    .is_ok()
            {
                self.forget(&session);
                return;
            }
            let stopping = session.stopping.load(Ordering::SeqCst);
            match self.api().session(credential, &session.session_id).await {
                Ok(current) if current.ended() => {
                    self.forget(&session);
                    self.ledger.forget(&session.name).await;
                }
                Ok(_) if !stopping => {
                    let id = session.session_id.clone();
                    self.state().checked_at.insert(id, now);
                }
                _ => {}
            }
        });
        stream::iter(checks)
            .buffer_unordered(4)
            .collect::<Vec<()>>()
            .await;
        if reap {
            self.reap_leftovers(credential).await;
        }
    }

    /// Stops a tracked session. Until Expo confirms, it stays tracked: listed,
    /// counted against the limit, and retried by the next listing.
    pub(super) async fn stop_tracked(
        &self,
        credential: &Credential,
        session: &Running,
    ) -> Result<(), ApiError> {
        session.stopping.store(true, Ordering::SeqCst);
        self.stop_session(credential, &session.session_id, &session.name)
            .await?;
        self.forget(session);
        Ok(())
    }

    fn reserve(self: &Arc<Self>, name: &str) -> Result<Slot, DeviceError> {
        let mut state = self.state();
        let pending = state.unresolved.len() + state.uncertain.len();
        let taken = state.sessions.len() + state.starting.len() + pending;
        let limit = self.config.max_concurrent_sessions;
        if taken as u64 >= limit {
            drop(state);
            let sessions = if limit == 1 { "session" } else { "sessions" };
            let limit = format!("{} is limited to {limit} running {sessions}.", self.label);
            return Err(self.unavailable(match pending {
                0 => format!("{limit} Close one in the Device panel first."),
                1 => format!(
                    "{limit} A session that failed to start or stop is still being cleaned up; \
                     try again shortly."
                ),
                many => format!(
                    "{limit} {many} sessions that failed to start or stop are still being \
                     cleaned up; try again shortly."
                ),
            }));
        }
        state.starting.insert(name.to_owned());
        Ok(Slot {
            sessions: self.clone(),
            name: name.to_owned(),
        })
    }

    /// Starts a session for `device`, in the host rather than the caller: a
    /// client that goes away leaves it starting and tracked, and a stop of the
    /// host gives it up and stops it.
    pub(super) async fn start(
        self: &Arc<Self>,
        device: &HostDevice,
        context: &OpenContext,
    ) -> Result<String, DeviceError> {
        let started = {
            let state = self.state();
            if state.gone {
                return Err(self.stopped_while_starting());
            }
            let (cancel, tracker) = &state.starts;
            let this = self.clone();
            let (platform, root) = (device.platform, context.workspace_root.clone());
            let (epoch, cancel) = (state.epoch, cancel.clone());
            tracker.spawn(async move { this.run_start(platform, root, epoch, cancel).await })
        };
        started
            .await
            .unwrap_or_else(|_| Err(self.stopped_while_starting()))
    }

    async fn run_start(
        self: Arc<Self>,
        platform: Platform,
        workspace: Option<String>,
        epoch: u64,
        cancel: CancellationToken,
    ) -> Result<String, DeviceError> {
        let suffix: String = self.context.uuids.v4().chars().take(6).collect();
        let name = format!("T3 Code · {} · {suffix}", self.label);
        // The credential comes first: without one, the answer is how to sign in,
        // not that the limit is reached.
        let credential = self.credential().await?;
        let _slot = self.reserve(&name)?;
        let app_id = match &self.config.app_id {
            Some(Some(id)) => Some(id.to_string()),
            _ => match workspace {
                Some(root) => {
                    // Reading a folder someone else filled may not end; a stop
                    // does not wait for it.
                    let found = tokio::task::spawn_blocking(move || find_project_id(root.as_ref()));
                    let found = cancel.run_until_cancelled(found).await;
                    found
                        .ok_or_else(|| self.stopped_while_starting())?
                        .unwrap_or_default()
                }
                None => None,
            },
        };
        let Some(app_id) = app_id.filter(|id| !id.is_empty()) else {
            return Err(self.unavailable(
                "No Expo project to run the session under. Choose one for this host in Settings, \
                 or open the device from a thread whose project names extra.eas.projectId in \
                 app.json or its app config.",
            ));
        };
        let entry = Entry {
            name: name.clone(),
            app_id,
            recorded_at: self.now() as f64,
            refused: None,
        };
        // Recorded first: a session the record cannot hold is never started.
        let recorded = entry.clone();
        self.ledger
            .update(move |mut entries| {
                entries.push(recorded);
                entries
            })
            .await?;
        if cancel.is_cancelled() || self.state().epoch != epoch {
            self.ledger.forget(&name).await;
            return Err(self.stopped_while_starting());
        }
        // The create is not given up: a session Expo made is always tracked or
        // stopped.
        let session_id = self.create(&credential, platform, &entry).await?;
        let tracked = cancel
            .run_until_cancelled(self.track(&credential, &session_id, &name, platform, epoch))
            .await
            .unwrap_or_else(|| Err(self.stopped_while_starting()));
        if tracked.is_err()
            && self
                .stop_session(&credential, &session_id, &name)
                .await
                .is_err()
        {
            // Still running and billed: owned, counted, and retried by listing.
            self.unresolved_set(&name, &session_id);
        }
        tracked.map(|()| session_id)
    }

    async fn create(
        &self,
        credential: &Credential,
        platform: Platform,
        entry: &Entry,
    ) -> Result<String, DeviceError> {
        let new = NewSession {
            app_id: &entry.app_id,
            android: platform == Platform::Android,
            name: &entry.name,
            agent_version: Tool::Agent.version(),
            max_run_minutes: self.config.max_session_minutes,
            max_idle_minutes: self.config.idle_minutes,
        };
        let error = match self.api().create(credential, &new).await {
            Ok(id) => return Ok(id),
            Err(error) => error,
        };
        // Unless Expo refused, it may have made the session before failing to
        // answer. Unlisted, it stays counted for a while. Refused, it made
        // nothing: the slot frees, but the record stays for the sweep in case
        // the refusal was misread.
        let (found, _) = self
            .stop_recorded(credential, std::slice::from_ref(entry))
            .await;
        if !found.contains(&entry.name) {
            if error.rejected {
                self.ledger.mark_refused(&entry.name).await;
            } else {
                let until = self.now() as f64 + UNCERTAIN_CREATE;
                self.uncertain_set(entry.clone(), until);
            }
        }
        let operation = "start a simulator session";
        Err(self.because(error.message(operation), expo_cause(&error, operation)))
    }

    fn boot_failed(&self, session_id: &str, reason: BootReason, cause: Value) -> DeviceError {
        DeviceError::Boot {
            host_id: self.id.clone(),
            device_id: session_id.to_owned(),
            reason,
            diagnostics: None,
            cause,
        }
    }

    async fn await_running(
        &self,
        credential: &Credential,
        session_id: &str,
    ) -> Result<(expo::Endpoint, Option<expo::Endpoint>), DeviceError> {
        let operation = "read a simulator session";
        loop {
            let mut left = RETRIES;
            let session = loop {
                match self.api().session(credential, session_id).await {
                    Ok(session) => break session,
                    Err(error) if left == 0 => {
                        let message = error.message(operation);
                        return Err(self.because(message, expo_cause(&error, operation)));
                    }
                    Err(_) => left -= 1,
                }
                self.context.clock.sleep(RETRY_AFTER).await;
            };
            if session.ended() {
                let message = format!(
                    "Expo Simulators session ended ({}) before it was ready",
                    session.status
                );
                let cause = defect("Error", &message);
                return Err(self.boot_failed(session_id, BootReason::LaunchFailed, cause));
            }
            if session.status == "IN_PROGRESS"
                && let Some(endpoints) = session.endpoints
            {
                return Ok(endpoints);
            }
            self.context.clock.sleep(POLL_INTERVAL).await;
        }
    }

    /// The id the preview host knows its device by.
    async fn preview_device(
        &self,
        origin: &str,
        token: &str,
        platform: Platform,
    ) -> Result<String, Value> {
        let kind = kind(platform);
        let url = format!("{origin}{}/api", kind.preview_prefix);
        let authorization = format!("Bearer {token}");
        let headers = [("authorization", authorization.as_str())];
        let mut left = RETRIES;
        loop {
            let sent = self
                .context
                .http
                .send(hyper::Method::GET, &url, &headers, None);
            let found = match timeout(&*self.context.clock, PREVIEW_TIMEOUT, sent).await {
                None => Err(defect("TimeoutError", "Operation timed out")),
                Some(Err(error)) => Err(defect("HttpClientError", &error.0)),
                Some(Ok(reply)) if !reply.ok() => Err(defect(
                    "HttpClientError",
                    &format!("StatusCode: non 2xx status code ({})", reply.status),
                )),
                Some(Ok(reply)) => serde_json::from_slice::<Value>(&reply.body)
                    .ok()
                    .and_then(|api| api[kind.id_field].as_str().map(str::to_owned))
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| defect("SchemaError", "The preview host named no device")),
            };
            match found {
                Err(_) if left > 0 => left -= 1,
                other => return other,
            }
            self.context.clock.sleep(RETRY_AFTER).await;
        }
    }

    /// Waits for a created session and starts tracking it.
    async fn track(
        &self,
        credential: &Credential,
        session_id: &str,
        name: &str,
        platform: Platform,
        epoch: u64,
    ) -> Result<(), DeviceError> {
        let ready = self.await_running(credential, session_id);
        let (agent, preview) = timeout(&*self.context.clock, START_TIMEOUT, ready)
            .await
            .unwrap_or_else(|| {
                let cause = defect("Error", "Expo Simulators session did not start in time");
                Err(self.boot_failed(session_id, BootReason::Timeout, cause))
            })?;
        let failed = |cause| self.boot_failed(session_id, BootReason::LaunchFailed, cause);
        let Some(preview) = preview else {
            return Err(failed(defect(
                "Error",
                "Expo Simulators returned no preview endpoint",
            )));
        };
        let origin = url::Url::parse(&preview.url)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .map(|url| url.origin().ascii_serialization())
            .ok_or_else(|| failed(defect("TypeError", "Invalid URL")))?;
        let remote_device_id = self
            .preview_device(&origin, &preview.token, platform)
            .await
            .map_err(failed)?;
        let mut state = self.state();
        if state.epoch != epoch {
            drop(state);
            return Err(self.stopped_while_starting());
        }
        state.sessions.push(Arc::new(Running {
            session_id: session_id.to_owned(),
            name: name.to_owned(),
            platform,
            remote_device_id,
            preview_origin: origin,
            preview_token: preview.token,
            agent,
            stopping: AtomicBool::new(false),
        }));
        Ok(())
    }

    /// Looks for leftovers in the background, as soon as there is a credential.
    pub(super) fn sweep(self: &Arc<Self>) {
        let state = self.state();
        let (cancel, tracker) = &state.background;
        let (this, cancel) = (self.clone(), cancel.clone());
        tracker.spawn(async move {
            let swept = async {
                if let Ok(credential) = this.credential().await {
                    this.reap_leftovers(&credential).await;
                }
            };
            cancel.run_until_cancelled(swept).await;
        });
    }

    /// From here on no start in progress makes a tracked session. The future
    /// waits until each has stopped the one it made.
    fn give_up_starts(&self) -> impl Future<Output = ()> + use<> {
        let taken = {
            let mut state = self.state();
            state.epoch += 1;
            let starts = std::mem::take(&mut state.starts);
            [starts, std::mem::take(&mut state.background)]
        };
        for (cancel, tracker) in &taken {
            cancel.cancel();
            tracker.close();
        }
        async move {
            for (_, tracker) in taken {
                tracker.wait().await;
            }
        }
    }

    /// Stops every session. One whose stop fails stays tracked for the next
    /// listing to retry, and stays in the record for the next server if this one
    /// leaves first.
    pub(super) async fn stop_all(&self) {
        let given_up = self.give_up_starts();
        let credential = self.credential_to_stop().await.ok();
        // The running sessions are asked at once: a create that hangs must not
        // use up the time a server that stops has for them.
        let stops = async {
            let Some(credential) = &credential else {
                return;
            };
            let stops = self.all().into_iter().map(|session| async move {
                let _ = self.stop_tracked(credential, &session).await;
            });
            stream::iter(stops)
                .buffer_unordered(4)
                .collect::<Vec<()>>()
                .await;
        };
        futures_util::future::join(stops, given_up).await;
        if let Some(credential) = &credential {
            self.retry_all_unresolved(credential).await;
            // Also a recorded session a create with an unknown outcome made
            // after all.
            self.reap_leftovers(credential).await;
        }
        if self.state().gone {
            self.ledger.close().await;
        }
    }

    /// The host is going away for good: no start after this.
    pub(super) fn go(&self) {
        let mut state = self.state();
        state.gone = true;
        state.starts.0.cancel();
    }

    /// For the tests: what counts against the limit beyond the sessions.
    #[cfg(test)]
    pub(super) fn pending(&self) -> usize {
        let state = self.state();
        state.unresolved.len() + state.uncertain.len()
    }
}
