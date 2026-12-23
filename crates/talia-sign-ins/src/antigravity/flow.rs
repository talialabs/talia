//! One instance's Google sign-in as a state machine (`makeAntigravityAuth`).
//!
//! It differs from [`crate::flow`] in what it says, in having no list of ways to
//! sign in, and in that a pasted address is visited here.

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use talia_acp::error::{AcpError, INTERNAL_ERROR, INVALID_PARAMS};
use talia_kernel::Env;
use talia_model::ProviderInstanceId;
use talia_prims::Clock;
use talia_prims::clock::timeout;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::{CancellationToken, DropGuard};
use tokio_util::task::TaskTracker;
use url::Url;

use super::{Authorization, Redirect, link};
use crate::flow::{
    Callback, Controls, Given, Phase, Refused, States, StopSessions, TIMEOUT, iso, refused,
};
use crate::states::{Teller, states};

const LOGOUT_TIMEOUT: Duration = Duration::from_secs(90);
const LOGOUT_FAILED: &str = "Antigravity sign-out failed. Try again.";
const FORWARD_TIMEOUT: Duration = Duration::from_secs(10);
/// The agent unpacks itself at each start.
const STARTUP_HINT: Duration = Duration::from_secs(90);
const NETWORK_HINT: Duration = Duration::from_secs(30);
const NOT_STARTED: &str = "Antigravity has not started after 90 seconds. Its runtime may be stuck starting on this machine.";
const NOT_CONNECTED: &str = "Antigravity has not reached Google after 30 seconds. Check this machine's network connection. Broken IPv6 is a common cause.";
const NOT_RESPONDING: &str =
    "Antigravity did not respond. Its runtime may not run on this machine.";
const UNREACHABLE: &str = "Antigravity could not reach Google. Check this machine's network connection, then start sign-in again.";
const NOT_DELIVERED: &str = "Could not deliver the sign-in response. Start sign-in again.";
const ALREADY_SENT: &str = "The sign-in response was already sent. Wait for Google to finish.";
const EXPIRED: &str = "Google sign-in expired. Start sign-in again.";
const WAITING_FOR_GOOGLE: &str = "Waiting for Google to finish sign-in.";
/// The name of the field for the code.
const CODE: &str = "code";

/// Why a sign-in or a sign-out failed.
#[derive(Debug)]
pub enum Failure {
    /// In words for the person.
    Refused(Refused),
    /// The agent's own error, which is not shown.
    Agent {
        error: AcpError,
        /// It was opening a session.
        opening: bool,
    },
}

impl From<Refused> for Failure {
    fn from(error: Refused) -> Self {
        Self::Refused(error)
    }
}

impl From<AcpError> for Failure {
    fn from(error: AcpError) -> Self {
        Self::Agent {
            error,
            opening: false,
        }
    }
}

/// How the agent signs in. Whatever it started has ended when a call ends.
#[async_trait]
pub trait Driver: Send + Sync {
    /// Whether the person signs in with Google, rather than with a key that the
    /// settings have.
    fn uses_browser(&self) -> bool;

    /// Ends soon after the attempt is [`Attempt::stopped`].
    async fn sign_in(&self, attempt: &Attempt) -> Result<(), Failure>;

    /// Ends soon after `given_up`.
    async fn sign_out(&self, given_up: &CancellationToken) -> Result<(), Failure>;

    /// Brings the agent the address that Google sent the browser to. Whether it
    /// took it.
    async fn forward(&self, callback: &Url) -> bool {
        link::forward(callback).await
    }
}

/// `safeAuthFailure`: what the person is told.
fn in_words(failure: &Failure, uses_browser: bool) -> String {
    let (error, opening) = match failure {
        Failure::Refused(error) => return error.detail.clone(),
        Failure::Agent { error, opening } => (error, *opening),
    };
    let words = match error {
        AcpError::Exited { how, .. } => {
            return format!("Antigravity exited unexpectedly{how}. Start sign-in again.");
        }
        AcpError::Request { code, message, .. } => {
            let lower = message.to_lowercase();
            let is_denied = ["access_denied", "denied access", "cancelled"]
                .iter()
                .any(|word| lower.contains(word));
            if message.contains("SUBSCRIPTION_REQUIRED") {
                Some("Google requires an eligible Antigravity subscription for this account.")
            } else if is_denied {
                Some("Google sign-in was not approved. Start sign-in again.")
            } else if opening && *code == INTERNAL_ERROR {
                Some(
                    "Antigravity authenticated, but could not initialize a session or load models.",
                )
            } else if !uses_browser && *code == INVALID_PARAMS {
                Some(
                    "Antigravity rejected the configured credentials. Check the provider settings.",
                )
            } else {
                None
            }
        }
        _ => None,
    };
    let words = words.unwrap_or(if uses_browser {
        "Google sign-in failed. Start sign-in again."
    } else {
        "Antigravity could not authenticate with the configured credentials."
    });
    words.to_owned()
}

#[derive(Clone)]
struct State {
    phase: Phase,
    flow_id: Option<String>,
    url: Option<String>,
    expires_at: Option<String>,
    message: Option<String>,
}

const IDLE: State = State {
    phase: Phase::Idle,
    flow_id: None,
    url: None,
    expires_at: None,
    message: None,
};

/// One attempt to sign in.
pub struct Attempt {
    id: String,
    /// The client session that started it, the only one to see and drive it.
    client: String,
    expires_at: i64,
    shared: Arc<Mutex<Shared>>,
    clock: Arc<dyn Clock>,
    stopped: CancellationToken,
    /// Ends when nothing of the attempt runs any more.
    ended: CancellationToken,
}

/// What only the active attempt has.
struct Active {
    attempt: Arc<Attempt>,
    pending: Option<Authorization>,
    submit: Option<oneshot::Sender<String>>,
    /// The agent has said hello.
    greeted: bool,
    answered: bool,
}

impl Attempt {
    fn active<T>(&self, change: impl FnOnce(&mut Shared) -> T) -> Option<T> {
        let mut shared = lock(&self.shared);
        let active = shared.active.as_ref();
        let is_active = active.is_some_and(|active| std::ptr::eq(&raw const *active.attempt, self));
        (is_active && shared.operation == Operation::SigningIn).then(|| change(&mut shared))
    }

    /// Shows the person Google's page. Another link than the first is an error.
    pub fn show(&self, url: &str, redirect: Redirect) -> Result<(), Failure> {
        let failed = |detail: &str| {
            Failure::from(AcpError::Transport {
                method: "authenticate".to_owned(),
                detail: detail.to_owned(),
            })
        };
        let link = Authorization::parse(url, redirect)
            .ok_or_else(|| failed("Antigravity returned an invalid Google sign-in URL"))?;
        let shown = self.active(|shared| {
            let active = shared.active.as_mut()?;
            if let Some(pending) = &active.pending {
                return Some(pending.url == link.url);
            }
            let url = link.url.clone();
            active.pending = Some(link);
            shared.takes_code = redirect == Redirect::Code;
            shared.state.phase = Phase::Waiting;
            shared.state.url = Some(url);
            let message = match redirect {
                Redirect::Loopback => {
                    "Open the Google sign-in link. If you are remote, paste the redirect URL here."
                }
                Redirect::Code => {
                    "Open the Google sign-in link, then paste the code from the Antigravity page here."
                }
            };
            shared.state.message = Some(message.to_owned());
            shared.tell();
            Some(true)
        });
        match shown.flatten() {
            Some(false) => Err(failed(
                "Antigravity started more than one Google sign-in request",
            )),
            _ => Ok(()),
        }
    }

    /// The code the person will paste, for a login that takes one.
    pub fn code(&self) -> oneshot::Receiver<String> {
        let (submit, code) = oneshot::channel();
        self.active(|shared| {
            if let Some(active) = &mut shared.active {
                active.submit = Some(submit);
            }
        });
        code
    }

    /// Waits for `work`, which starts the agent. The person is told if that
    /// takes long.
    pub async fn starting<T, E>(&self, work: impl Future<Output = Result<T, E>>) -> Result<T, E> {
        let started = self.explained(STARTUP_HINT, NOT_STARTED, work).await?;
        self.active(|shared| {
            if let Some(active) = &mut shared.active {
                active.greeted = true;
            }
        });
        Ok(started)
    }

    /// Waits for `work`, which needs Google. The person is told if they see
    /// nothing of it for long.
    pub async fn connecting<T>(&self, work: impl Future<Output = T>) -> T {
        self.explained(NETWORK_HINT, NOT_CONNECTED, work).await
    }

    async fn explained<T>(&self, after: Duration, why: &str, work: impl Future<Output = T>) -> T {
        tokio::pin!(work);
        tokio::select! {
            done = &mut work => return done,
            () = self.clock.sleep(after) => {}
        }
        self.active(|shared| {
            if shared.state.phase == Phase::Starting {
                shared.state.message = Some(why.to_owned());
                shared.tell();
            }
        });
        work.await
    }

    /// Google is done, and the account is being looked at.
    pub fn checking(&self) {
        self.active(|shared| {
            if let Some(active) = &mut shared.active {
                active.pending = None;
            }
            shared.verify("Checking Antigravity access and models.");
        });
    }

    /// Ends when the attempt is given up or its time is over.
    pub async fn stopped(&self) {
        self.stopped.cancelled().await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Idle,
    SigningIn,
    SigningOut,
    Cancelling,
    Closed,
}

struct Watcher {
    client: String,
    teller: Teller,
}

struct Shared {
    instance: ProviderInstanceId,
    operation: Operation,
    active: Option<Active>,
    /// Whose attempt `state` tells of. `None`: everybody sees all of it.
    client: Option<String>,
    state: State,
    /// The link of `state` ends with a code to paste.
    takes_code: bool,
    watchers: Vec<Watcher>,
    /// Ends the sessions that are just opening with the credentials.
    access: CancellationToken,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// What a call answers.
    fn answer(&self, state: &State) -> Value {
        json!({
            "instanceId": self.instance,
            "phase": state.phase,
            "flowId": state.flow_id,
            "authorizationUrl": state.url,
            "expiresAt": state.expires_at,
            "message": state.message,
        })
    }

    /// What a subscriber sees. How to finish an attempt is for the client that
    /// started it.
    fn shown_to(&self, client: &str) -> Value {
        let mut state = self.state.clone();
        if self.client.as_ref().is_some_and(|owner| owner != client) {
            state.flow_id = None;
            state.url = None;
            state.expires_at = None;
            if matches!(
                state.phase,
                Phase::Starting | Phase::Waiting | Phase::Verifying
            ) {
                state.message = Some("Sign-in is in progress in another client.".to_owned());
            }
        }
        let mut shown = self.answer(&state);
        shown["credentialOwner"] = json!("provider");
        shown["interaction"] = match (&state.phase, &state.url, &state.flow_id) {
            (Phase::Waiting, Some(_), Some(id)) if self.takes_code => json!({
                "type": "credentials",
                "id": id,
                "fields": [{"name": CODE, "label": "Code from the Antigravity page", "secret": false}],
            }),
            (Phase::Waiting, Some(url), Some(id)) => json!({
                "type": "browser",
                "id": id,
                "url": url,
                "requiresConsent": false,
                "acceptsCallback": true,
            }),
            _ => Value::Null,
        };
        shown
    }

    fn tell(&mut self) {
        let mut watchers = std::mem::take(&mut self.watchers);
        watchers.retain_mut(|watcher| {
            let state = self.shown_to(&watcher.client);
            watcher.teller.tell(state, false)
        });
        self.watchers = watchers;
    }

    fn verify(&mut self, message: &str) {
        self.state.phase = Phase::Verifying;
        self.state.url = None;
        self.state.message = Some(message.to_owned());
        self.tell();
    }

    /// The attempt is over.
    fn end(&mut self, phase: Phase, message: String) {
        self.state.phase = phase;
        self.state.url = None;
        self.state.expires_at = None;
        self.state.message = Some(message);
        self.tell();
    }

    /// Opening sessions end; later ones are admitted again once it is idle.
    fn withdraw_access(&mut self) {
        std::mem::take(&mut self.access).cancel();
    }
}

struct Inner {
    env: Env,
    driver: Arc<dyn Driver>,
    shared: Arc<Mutex<Shared>>,
    /// All that may still change the credentials. Whoever does takes a token
    /// before it looks whether the flow is closed, so [`Flow::close`] misses none.
    changes: TaskTracker,
    /// Ends when the instance is gone.
    closed: CancellationToken,
}

impl Inner {
    async fn sign_out(&self) -> Result<(), Failure> {
        let given_up = CancellationToken::new();
        let work = self.driver.sign_out(&given_up);
        tokio::pin!(work);
        let words = tokio::select! {
            done = &mut work => return done,
            () = self.env.clock.sleep(LOGOUT_TIMEOUT) => "Antigravity sign-out timed out.",
            () = self.closed.cancelled() => LOGOUT_FAILED,
        };
        given_up.cancel();
        let _ = work.await;
        Err(refused("logout", words).into())
    }

    /// Runs an attempt to its end and says how it went, unless it was given up.
    async fn run(&self, attempt: &Attempt, stop: StopSessions) {
        let work = async {
            stop.await?;
            if attempt.stopped.is_cancelled() {
                return Err(refused("start", EXPIRED).into());
            }
            self.driver.sign_in(attempt).await
        };
        // A panic must not leave the instance changing for ever.
        let work = AssertUnwindSafe(work).catch_unwind();
        tokio::pin!(work);
        let uses_browser = self.driver.uses_browser();
        let result = tokio::select! {
            result = &mut work => match result {
                Ok(result) => result.map_err(|failure| in_words(&failure, uses_browser)),
                Err(_) => Err("Google sign-in failed. Start sign-in again.".to_owned()),
            },
            () = self.env.clock.sleep(TIMEOUT) => {
                let words = {
                    let shared = lock(&self.shared);
                    let greeted = shared.active.as_ref().is_some_and(|active| active.greeted);
                    match (shared.state.phase, greeted) {
                        (Phase::Starting, true) => UNREACHABLE,
                        (Phase::Starting, false) => NOT_RESPONDING,
                        _ => EXPIRED,
                    }
                };
                // It is told to stop and waited for.
                attempt.stopped.cancel();
                let _ = work.await;
                Err(words.to_owned())
            }
        };
        attempt.active(|shared| {
            shared.active = None;
            shared.operation = Operation::Idle;
            let done = if uses_browser {
                "Signed in with Google."
            } else {
                "Connected to Antigravity."
            };
            match result {
                Ok(()) => shared.end(Phase::Succeeded, done.to_owned()),
                Err(words) => shared.end(Phase::Failed, words),
            }
        });
    }

    /// Gives an attempt up and waits until nothing of it runs. The state it
    /// leaves, unless the attempt is over already.
    async fn give_up(&self, attempt: &Attempt, phase: Phase, message: &str) -> Option<Value> {
        let left = attempt.active(|shared| {
            shared.active = None;
            shared.operation = Operation::Cancelling;
            shared.end(phase, message.to_owned());
            shared.answer(&shared.state)
        })?;
        attempt.stopped.cancel();
        attempt.ended.cancelled().await;
        let mut shared = lock(&self.shared);
        if shared.operation == Operation::Cancelling {
            shared.operation = Operation::Idle;
        }
        Some(left)
    }
}

/// The sign-in of one Antigravity instance.
pub struct Flow {
    inner: Arc<Inner>,
}

impl Flow {
    pub fn new(instance: ProviderInstanceId, driver: Arc<dyn Driver>, env: Env) -> Self {
        let shared = Shared {
            instance,
            operation: Operation::Idle,
            active: None,
            client: None,
            state: IDLE,
            takes_code: false,
            watchers: Vec::new(),
            access: CancellationToken::new(),
        };
        Self {
            inner: Arc::new(Inner {
                env,
                driver,
                shared: Arc::new(Mutex::new(shared)),
                changes: TaskTracker::new(),
                closed: CancellationToken::new(),
            }),
        }
    }

    /// `onSignedInElsewhere`: to be called when a session has opened. What went
    /// wrong with a sign-in before is no longer of interest then. Everybody is
    /// told the state again, as upstream does, even when it is the same.
    pub fn session_opened(&self) -> impl Fn() + Send + Sync + 'static {
        let shared = Arc::downgrade(&self.inner.shared);
        move || {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let mut shared = lock(&shared);
            if shared.operation == Operation::Idle
                && matches!(shared.state.phase, Phase::Failed | Phase::Cancelled)
            {
                shared.client = None;
                shared.state = IDLE;
            }
            shared.tell();
        }
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        lock(&self.inner.shared)
    }

    /// The attempt `id` if `client` started it and still has time.
    fn attempt(
        &self,
        client: &str,
        id: &str,
        operation: &'static str,
    ) -> Result<(MutexGuard<'_, Shared>, Arc<Attempt>), Refused> {
        let now = self.inner.env.clock.now_millis();
        let shared = self.shared();
        let active = shared.active.as_ref().map(|active| &active.attempt);
        let attempt = active.filter(|attempt| attempt.id == id && attempt.client == client);
        let Some(attempt) = attempt.cloned() else {
            return Err(refused(
                operation,
                "This sign-in is no longer active in this client.",
            ));
        };
        if now >= attempt.expires_at {
            return Err(refused(operation, EXPIRED));
        }
        Ok((shared, attempt))
    }
}

#[async_trait]
impl Controls for Flow {
    fn is_changing(&self) -> bool {
        self.shared().operation != Operation::Idle
    }

    fn changing_words(&self) -> &'static str {
        "Antigravity sign-in or sign-out is in progress. Try again after it finishes."
    }

    fn access(&self) -> CancellationToken {
        self.shared().access.clone()
    }

    async fn subscribe(&self, client: &str) -> States {
        let (mut teller, states) = states();
        let mut shared = self.shared();
        teller.tell(shared.shown_to(client), false);
        shared.watchers.push(Watcher {
            client: client.to_owned(),
            teller,
        });
        states
    }

    async fn start(
        &self,
        client: &str,
        _method: Option<String>,
        _callback: Callback,
        stop: StopSessions,
    ) -> Result<Value, Refused> {
        let change = self.inner.changes.token();
        let lasts = i64::try_from(TIMEOUT.as_millis()).unwrap_or(i64::MAX);
        let mut shared = self.shared();
        if shared.operation == Operation::SigningIn
            && let Some(active) = &shared.active
            && active.attempt.client == client
        {
            return Ok(shared.answer(&shared.state));
        }
        if shared.operation != Operation::Idle {
            return Err(refused(
                "start",
                "Antigravity setup is already in progress.",
            ));
        }
        let expires_at = self.inner.env.clock.now_millis().saturating_add(lasts);
        let attempt = Arc::new(Attempt {
            id: self.inner.env.uuids.v4(),
            client: client.to_owned(),
            expires_at,
            shared: Arc::clone(&self.inner.shared),
            clock: Arc::clone(&self.inner.env.clock),
            stopped: CancellationToken::new(),
            ended: CancellationToken::new(),
        });
        shared.operation = Operation::SigningIn;
        shared.active = Some(Active {
            attempt: Arc::clone(&attempt),
            pending: None,
            submit: None,
            greeted: false,
            answered: false,
        });
        shared.client = Some(client.to_owned());
        shared.takes_code = false;
        let message = if self.inner.driver.uses_browser() {
            "Starting Google sign-in."
        } else {
            "Checking credentials."
        };
        shared.state = State {
            phase: Phase::Starting,
            flow_id: Some(attempt.id.clone()),
            expires_at: Some(iso(expires_at)),
            message: Some(message.to_owned()),
            ..IDLE
        };
        shared.tell();
        // First, so that a session either is there to be stopped or does not
        // open any more.
        shared.withdraw_access();
        let started = shared.answer(&shared.state);
        drop(shared);
        let inner = Arc::clone(&self.inner);
        let ended: DropGuard = attempt.ended.clone().drop_guard();
        tokio::spawn(async move {
            inner.run(&attempt, stop).await;
            drop((ended, change));
        });
        Ok(started)
    }

    async fn complete(&self, client: &str, id: &str, text: String) -> Result<Value, Refused> {
        let (attempt, callback) = {
            let (mut shared, attempt) = self.attempt(client, id, "complete")?;
            let active = shared.active.as_mut();
            let Some(active) = active.filter(|active| active.pending.is_some() && !active.answered)
            else {
                let answered = shared.active.as_ref().is_some_and(|active| active.answered);
                return Err(refused(
                    "complete",
                    if answered {
                        ALREADY_SENT
                    } else {
                        "Wait for the Google sign-in link before you send a redirect URL."
                    },
                ));
            };
            let pending = active.pending.as_ref();
            let callback = pending.map(|pending| pending.callback(&text));
            let callback = callback.unwrap_or(Err(NOT_DELIVERED));
            let callback = callback.map_err(|detail| refused("complete", detail))?;
            active.answered = true;
            shared.verify(WAITING_FOR_GOOGLE);
            (attempt, callback)
        };
        let forwarded = tokio::select! {
            taken = timeout(&*self.inner.env.clock, FORWARD_TIMEOUT, self.inner.driver.forward(&callback)) => {
                taken.unwrap_or(false)
            }
            () = attempt.stopped() => return Err(refused("complete", NOT_DELIVERED)),
        };
        if !forwarded {
            let (inner, attempt) = (Arc::clone(&self.inner), Arc::clone(&attempt));
            tokio::spawn(async move {
                inner.give_up(&attempt, Phase::Failed, NOT_DELIVERED).await;
            });
            return Err(refused("complete", NOT_DELIVERED));
        }
        let shared = self.shared();
        Ok(shared.answer(&shared.state))
    }

    async fn respond(
        &self,
        client: &str,
        id: &str,
        interaction: &str,
        given: Option<Given>,
    ) -> Result<Value, Refused> {
        let (mut shared, _) = self.attempt(client, id, "respond")?;
        let active = shared.active.as_mut();
        let Some(active) = active.filter(|active| {
            active.pending.is_some() && active.submit.is_some() && !active.answered
        }) else {
            let answered = shared.active.as_ref().is_some_and(|active| active.answered);
            return Err(refused(
                "respond",
                if answered {
                    ALREADY_SENT
                } else {
                    "Wait for the Google sign-in link before you send a code."
                },
            ));
        };
        let code = match &given {
            Some(Given::Credentials(values)) if interaction == id => {
                let typed = values.get(CODE).map_or("", String::as_str);
                active.pending.as_ref().and_then(|link| link.code(typed))
            }
            _ => None,
        };
        let code = code.ok_or_else(|| {
            refused(
                "respond",
                "Paste the code from the Antigravity page, or that page's full URL.",
            )
        })?;
        active.answered = true;
        if let Some(submit) = active.submit.take() {
            let _ = submit.send(code);
        }
        shared.verify(WAITING_FOR_GOOGLE);
        Ok(shared.answer(&shared.state))
    }

    async fn cancel(&self, client: &str, id: &str) -> Result<Value, Refused> {
        let (shared, attempt) = self.attempt(client, id, "cancel")?;
        drop(shared);
        let message = "Google sign-in was cancelled.";
        let left = self.inner.give_up(&attempt, Phase::Cancelled, message);
        match left.await {
            Some(left) => Ok(left),
            // It has just ended by itself.
            None => {
                let shared = self.shared();
                Ok(shared.answer(&shared.state))
            }
        }
    }

    async fn logout(&self, stop: StopSessions) -> Result<Value, Refused> {
        let _change = self.inner.changes.token();
        let active = {
            let mut shared = self.shared();
            if !matches!(shared.operation, Operation::Idle | Operation::SigningIn) {
                return Err(refused("logout", "Antigravity setup is already stopping."));
            }
            shared.operation = Operation::SigningOut;
            let active = shared.active.take();
            if active.is_some() {
                let message = "Google sign-in was cancelled by sign-out.";
                shared.end(Phase::Cancelled, message.to_owned());
            }
            shared.withdraw_access();
            active
        };
        let work = async {
            let stopped = stop.await;
            if let Some(active) = active {
                active.attempt.stopped.cancel();
                active.attempt.ended.cancelled().await;
            }
            stopped?;
            self.inner.sign_out().await
        };
        // A panic must not leave the instance changing for ever.
        let result = AssertUnwindSafe(work).catch_unwind().await;
        let mut shared = self.shared();
        if shared.operation == Operation::SigningOut {
            shared.operation = Operation::Idle;
        }
        let done = matches!(result, Ok(Ok(())));
        shared.client = None;
        shared.state = State {
            phase: if done { Phase::Idle } else { Phase::Failed },
            message: Some(
                if done {
                    "Signed out of Google."
                } else {
                    LOGOUT_FAILED
                }
                .to_owned(),
            ),
            ..IDLE
        };
        shared.tell();
        match result {
            Ok(Ok(())) => Ok(shared.answer(&shared.state)),
            Ok(Err(Failure::Refused(error))) => Err(error),
            _ => Err(refused("logout", LOGOUT_FAILED)),
        }
    }

    /// No other instance has its credentials.
    async fn invalidate(&self) {}

    fn close(&self) -> BoxFuture<'static, ()> {
        let active = {
            let mut shared = self.shared();
            shared.operation = Operation::Closed;
            shared.withdraw_access();
            shared.active.take()
        };
        if let Some(active) = active {
            active.attempt.stopped.cancel();
        }
        self.inner.closed.cancel();
        let changes = self.inner.changes.clone();
        changes.close();
        Box::pin(async move { changes.wait().await })
    }
}
