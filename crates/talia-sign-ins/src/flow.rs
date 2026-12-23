//! One provider instance's sign-in as a state machine: upstream's
//! `providerAuthFlow.ts`. What a driver does to sign in is its [`SignIn`]; who
//! may drive it, what clients see, and that only one thing happens at a time is
//! decided here.
//!
//! Nothing here is logged: a link, a code and a password pass through.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde::Serialize;
use serde_json::{Value, json};
use talia_contracts::ProviderInstanceId;
use talia_kernel::Env;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::{CancellationToken, DropGuard};
use tokio_util::task::TaskTracker;

pub use crate::states::States;
use crate::states::{Teller, states};

/// How long a person has to finish.
pub const TIMEOUT: Duration = Duration::from_secs(300);

/// Why something was not done, in words for the user. They may hold what an
/// agent said of it, and the last lines a login command printed, with what was
/// typed there if the command echoed it: so they are not for a log.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{detail}")]
pub struct Refused {
    pub operation: &'static str,
    pub detail: String,
}

pub fn refused(operation: &'static str, detail: impl Into<String>) -> Refused {
    Refused {
        operation,
        detail: detail.into(),
    }
}

/// `ProviderAuthMethod`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Method {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_remove: Option<bool>,
    pub name: String,
    pub description: Option<String>,
    /// `agent`, `terminal` or `credentials`.
    #[serde(rename = "type")]
    pub kind: &'static str,
}

/// What a person pastes back: the address the browser ended at, or a code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CallbackKind {
    Url,
    Code,
}

/// Something to type in, such as an API key.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    /// Not to be shown while it is typed.
    pub secret: bool,
}

/// `ProviderAuthInteraction`: what the client asks the person for. No `Debug`,
/// as a link is worth as much as the login it starts.
#[derive(Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Interaction {
    Browser {
        id: String,
        url: String,
        requires_consent: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        accepts_callback: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        callback_kind: Option<CallbackKind>,
    },
    DeviceCode {
        id: String,
        url: String,
        user_code: String,
    },
    /// A login command that runs in a terminal: the last of what it printed,
    /// and how much it ever printed, in UTF-16 units.
    Terminal {
        id: String,
        output: String,
        output_offset: u64,
    },
    Credentials {
        id: String,
        fields: Vec<Field>,
    },
}

impl Interaction {
    fn id(&self) -> &str {
        match self {
            Self::Browser { id, .. }
            | Self::DeviceCode { id, .. }
            | Self::Terminal { id, .. }
            | Self::Credentials { id, .. } => id,
        }
    }

    fn url(&self) -> Option<&str> {
        match self {
            Self::Browser { url, .. } | Self::DeviceCode { url, .. } => Some(url),
            Self::Terminal { .. } | Self::Credentials { .. } => None,
        }
    }

    fn takes_callback(&self) -> bool {
        matches!(
            self,
            Self::Browser {
                accepts_callback: Some(true),
                ..
            }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Idle,
    Starting,
    Waiting,
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
}

/// `ProviderAuthState`, without the instance and whose credentials they are.
#[derive(Clone, PartialEq)]
struct State {
    phase: Phase,
    flow_id: Option<String>,
    expires_at: Option<String>,
    message: Option<String>,
    /// `None` until they are known.
    methods: Option<Vec<Method>>,
    interaction: Option<Interaction>,
}

impl State {
    fn idle(methods: Option<Vec<Method>>) -> Self {
        Self {
            phase: Phase::Idle,
            flow_id: None,
            expires_at: None,
            message: None,
            methods,
            interaction: None,
        }
    }
}

/// Whether the credentials are the agent's own or kept by the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Owner {
    Provider,
    T3,
}

/// How a driver signs in, out, and in which ways.
#[async_trait]
pub trait SignIn: Send + Sync {
    async fn methods(&self) -> Result<Vec<Method>, Refused>;
    /// The way taken when the client names none. Default: the first.
    fn default_method(&self) -> Option<&str> {
        None
    }
    /// Signs in with one of its methods. The whole attempt has a deadline and
    /// can be given up: then [`Attempt::stopped`] ends, and this has to end what
    /// it started and return, whatever it returns.
    async fn authenticate(&self, method: &str, attempt: &Attempt) -> Result<(), Refused>;
    /// What to tell the person, if not that they are signed out.
    async fn logout(&self) -> Result<Option<String>, Refused>;
    /// Whether the ways to sign in are accounts that were used before: signing
    /// in and out changes them, and they can be removed.
    fn saves_accounts(&self) -> bool {
        false
    }
    async fn remove_method(&self, _method: &str) -> Result<(), Refused> {
        Err(refused("removeMethod", NO_REMOVAL))
    }
    /// The credentials can be used again, changed or not: something that began
    /// to change them is over. Not to be waited for.
    fn settled(&self) {}
}

/// For a driver whose ways to sign in are always the same.
const NO_REMOVAL: &str = "This provider does not support removing saved sign-in methods.";

/// What the browser is to do when it is done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Callback {
    /// Which side it comes back to.
    pub mode: Option<CallbackMode>,
    /// The page of the app the person started from.
    pub return_url: Option<String>,
}

/// Ends the sessions that run on the credentials that are about to change.
pub type StopSessions = BoxFuture<'static, Result<(), Refused>>;

/// What the calls of a client do to an instance's sign-in.
#[async_trait]
pub trait Controls: Send + Sync {
    /// Whether credentials may just be changing.
    fn is_changing(&self) -> bool;
    /// Why a session cannot open meanwhile.
    fn changing_words(&self) -> &'static str;
    /// Ends when the credentials a session is opened with are given up.
    fn access(&self) -> CancellationToken;
    /// Every state from the present one on, as `client` may see them.
    async fn subscribe(&self, client: &str) -> States;
    /// Starts an attempt, or shows a client the one it has running.
    async fn start(
        &self,
        client: &str,
        method: Option<String>,
        callback: Callback,
        stop: StopSessions,
    ) -> Result<Value, Refused>;
    /// Hands over what the person pasted.
    async fn complete(&self, client: &str, id: &str, text: String) -> Result<Value, Refused>;
    /// Hands over what the person entered for `interaction`. `given` is `None`
    /// for an answer that no sign-in here asks for.
    async fn respond(
        &self,
        client: &str,
        id: &str,
        interaction: &str,
        given: Option<Given>,
    ) -> Result<Value, Refused>;
    /// Gives an attempt up and waits until nothing of it runs.
    async fn cancel(&self, client: &str, id: &str) -> Result<Value, Refused>;
    /// Gives up an attempt that runs, ends the sessions and signs out.
    async fn logout(&self, stop: StopSessions) -> Result<Value, Refused>;
    /// Forgets one of the accounts that were used before.
    async fn remove_method(&self, _method: &str) -> Result<Value, Refused> {
        Err(refused("removeMethod", NO_REMOVAL))
    }
    /// Another instance with the same credentials has changed them.
    async fn invalidate(&self);
    /// The instance is gone or its settings are others. Ends once nothing runs
    /// any more that may change the credentials.
    fn close(&self) -> BoxFuture<'static, ()>;
}

/// What the person gives back. No `Debug`, as it is not to be logged.
pub enum Given {
    /// The address or code they pasted.
    Pasted(String),
    /// The fields of [`Interaction::Credentials`], by name.
    Credentials(BTreeMap<String, String>),
    /// Whether a page may be opened, of an [`Interaction::Browser`] that asks.
    Consent(bool),
    /// What was typed into an [`Interaction::Terminal`], and its size.
    Terminal {
        data: String,
        /// `data` holds one byte in each UTF-16 unit.
        binary: bool,
        /// Columns and rows.
        size: Option<(u16, u16)>,
    },
}

/// An answer of the person.
pub struct Reply {
    pub given: Given,
    answer: oneshot::Sender<Result<(), Refused>>,
}

impl Reply {
    /// What was pasted; nothing if they gave something else.
    pub fn pasted(&self) -> &str {
        match &self.given {
            Given::Pasted(text) => text,
            Given::Credentials(_) | Given::Consent(_) | Given::Terminal { .. } => "",
        }
    }

    /// One of the fields.
    pub fn field(&self, name: &str) -> &str {
        match &self.given {
            Given::Credentials(values) => values.get(name).map_or("", String::as_str),
            Given::Pasted(_) | Given::Consent(_) | Given::Terminal { .. } => "",
        }
    }

    /// Tells the client that asked. It is shown the state as it is now.
    pub fn answer(self, result: Result<(), Refused>) {
        let _ = self.answer.send(result);
    }
}

/// The answers to one interaction. Whoever asks after it is dropped is refused.
pub struct Replies(mpsc::Receiver<Reply>);

impl Replies {
    /// Waits for ever once the interaction takes no more answers.
    pub async fn next(&mut self) -> Reply {
        match self.0.recv().await {
            Some(reply) => reply,
            None => std::future::pending().await,
        }
    }
}

/// Which side the browser comes back to when it is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallbackMode {
    /// It runs on the server's machine.
    Server,
    Client,
}

/// One attempt to sign in.
pub struct Attempt {
    pub id: String,
    pub callback: Callback,
    /// The client session that started it, the only one to see and drive it.
    client: String,
    expires_at: i64,
    flow: Arc<Inner>,
    stopped: CancellationToken,
    /// Ends when nothing of the attempt runs any more.
    ended: CancellationToken,
    replies: Mutex<Option<mpsc::Sender<Reply>>>,
    /// An answer to an interaction is being looked at.
    responding: AtomicBool,
}

impl Attempt {
    /// Shows the person what to do next.
    pub fn ask(&self, interaction: Interaction) -> Replies {
        let (sender, receiver) = mpsc::channel(1);
        *lock(&self.replies) = Some(sender);
        self.publish(|state| {
            state.phase = Phase::Waiting;
            state.interaction = Some(interaction);
            state.message = Some("Complete sign-in to continue.".to_owned());
        });
        Replies(receiver)
    }

    /// Shows the interaction of the last [`Attempt::ask`] as it is now. Its
    /// answers go on to the same place. A watcher that has not read the one
    /// before gets only this one.
    pub fn show(&self, interaction: Interaction) {
        let mut shared = lock(&self.flow.shared);
        if shared.is_active(self) {
            shared.state.phase = Phase::Waiting;
            shared.state.interaction = Some(interaction);
            shared.told(true);
        }
    }

    /// The person is done, and it is being checked.
    pub fn verifying(&self) {
        *lock(&self.replies) = None;
        self.publish(|state| {
            state.phase = Phase::Verifying;
            state.interaction = None;
            state.message = Some("Checking provider sign-in.".to_owned());
        });
    }

    /// Ends when the attempt is given up or its time is over.
    pub async fn stopped(&self) {
        self.stopped.cancelled().await;
    }

    fn publish(&self, change: impl FnOnce(&mut State)) {
        let mut shared = lock(&self.flow.shared);
        if shared.is_active(self) {
            change(&mut shared.state);
            shared.tell();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Idle,
    SigningIn,
    /// An attempt is being ended or the credentials removed.
    Stopping,
    Closed,
}

struct Watcher {
    client: String,
    teller: Teller,
}

struct Shared {
    instance: ProviderInstanceId,
    owner: Owner,
    operation: Operation,
    active: Option<Arc<Attempt>>,
    /// Whose attempt `state` tells of. `None`: everybody sees all of it.
    client: Option<String>,
    state: State,
    watchers: Vec<Watcher>,
    /// Ends the sessions that are just opening with the credentials.
    access: CancellationToken,
}

impl Shared {
    fn is_active(&self, attempt: &Attempt) -> bool {
        let active = self.active.as_ref();
        active.is_some_and(|active| std::ptr::eq(&raw const **active, attempt))
    }

    /// The state as `client` may see it: how to finish an attempt is for the
    /// client that started it.
    fn shown_to(&self, client: &str) -> Value {
        let mut state = self.state.clone();
        if self.client.as_ref().is_some_and(|owner| owner != client) {
            state.flow_id = None;
            state.interaction = None;
            state.expires_at = None;
            if self.active.is_some() {
                state.message = Some("Sign-in is in progress in another client.".to_owned());
            }
        }
        self.wire(&state)
    }

    fn wire(&self, state: &State) -> Value {
        let url = state.interaction.as_ref().and_then(Interaction::url);
        let mut wire = json!({
            "instanceId": self.instance,
            "phase": state.phase,
            "flowId": state.flow_id,
            "authorizationUrl": url,
            "expiresAt": state.expires_at,
            "message": state.message,
            "methods": state.methods,
            "interaction": state.interaction,
            "credentialOwner": self.owner,
        });
        if state.methods.is_none()
            && let Some(wire) = wire.as_object_mut()
        {
            wire.shift_remove("methods");
        }
        wire
    }

    fn tell(&mut self) {
        self.told(false);
    }

    /// `newer`: only a newer look of what was told last.
    fn told(&mut self, newer: bool) {
        let mut watchers = std::mem::take(&mut self.watchers);
        watchers.retain_mut(|watcher| {
            let state = self.shown_to(&watcher.client);
            watcher.teller.tell(state, newer)
        });
        self.watchers = watchers;
    }

    /// Everybody sees `state`, which belongs to no attempt.
    fn set(&mut self, state: State) {
        self.client = None;
        self.state = state;
        self.tell();
    }

    fn known_methods(&self) -> Option<Vec<Method>> {
        Some(self.state.methods.clone().unwrap_or_default())
    }

    fn settle(&mut self) {
        if self.operation == Operation::Stopping {
            self.operation = Operation::Idle;
        }
    }

    /// Opening sessions end; later ones are admitted again once it is idle.
    fn withdraw_access(&mut self) {
        std::mem::take(&mut self.access).cancel();
    }
}

struct Inner {
    env: Env,
    sign_in: Arc<dyn SignIn>,
    /// Upstream's semaphore: held while a call decides, and while it hands an
    /// answer over.
    deciding: tokio::sync::Mutex<()>,
    shared: Mutex<Shared>,
    /// Ends once the ways to sign in were asked for the first time.
    asked: CancellationToken,
    /// All that may still change the credentials. Whoever does takes a token
    /// before it looks whether the flow is closed, so [`Flow::close`] misses none.
    changes: TaskTracker,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    async fn refresh_methods(&self) {
        let methods = self.sign_in.methods().await;
        let mut shared = lock(&self.shared);
        match methods {
            Ok(methods) => shared.state.methods = Some(methods),
            Err(error) => {
                shared.state.methods = shared.known_methods();
                shared.state.message = Some(error.detail);
            }
        }
        shared.tell();
    }

    async fn stop_sessions(&self, stop: StopSessions) -> Result<(), Refused> {
        // First, so that a session either is there to be stopped or does not
        // open any more.
        lock(&self.shared).withdraw_access();
        stop.await
    }

    async fn attempt(
        &self,
        attempt: &Attempt,
        method: Option<String>,
        stop: StopSessions,
    ) -> Result<(), Refused> {
        let methods = tokio::select! {
            methods = self.sign_in.methods() => methods?,
            () = attempt.stopped() => return Err(refused("start", "Sign-in was given up.")),
        };
        attempt.publish(|state| state.methods = Some(methods.clone()));
        let wanted = method.as_deref().or(self.sign_in.default_method());
        let method = match wanted {
            Some(wanted) => methods.iter().find(|method| method.id == wanted),
            None => methods.first(),
        };
        let Some(method) = method else {
            return Err(refused(
                "start",
                "The provider did not advertise this sign-in method.",
            ));
        };
        self.stop_sessions(stop).await?;
        if attempt.stopped.is_cancelled() {
            return Err(refused("start", "Sign-in was given up."));
        }
        self.sign_in.authenticate(&method.id, attempt).await
    }

    /// Runs an attempt to its end and says how it went, unless it was given up.
    async fn run(&self, attempt: &Attempt, method: Option<String>, stop: StopSessions) {
        let expired = async {
            self.env.clock.sleep(TIMEOUT).await;
            attempt.stopped.cancel();
        };
        // A panic must not leave the instance changing for ever.
        let work = AssertUnwindSafe(self.attempt(attempt, method, stop)).catch_unwind();
        tokio::pin!(work, expired);
        let result = tokio::select! {
            result = &mut work => result
                .unwrap_or_else(|_| Err(refused("start", "Sign-in failed. Start again."))),
            // It is told to stop and waited for.
            () = &mut expired => {
                let _ = work.await;
                Err(refused("start", "Sign-in expired. Start again."))
            }
        };
        let _deciding = self.deciding.lock().await;
        if self.sign_in.saves_accounts() && lock(&self.shared).is_active(attempt) {
            self.refresh_methods().await;
        }
        let mut shared = lock(&self.shared);
        if !shared.is_active(attempt) {
            return;
        }
        shared.state = State {
            phase: if result.is_ok() {
                Phase::Succeeded
            } else {
                Phase::Failed
            },
            expires_at: None,
            interaction: None,
            message: Some(match result {
                Ok(()) => "Sign-in complete.".to_owned(),
                Err(error) => error.detail,
            }),
            ..shared.state.clone()
        };
        shared.operation = Operation::Idle;
        shared.tell();
        // After it was told: upstream's other clients read "in progress in
        // another client" beside how it ended.
        shared.active = None;
        drop(shared);
        self.sign_in.settled();
    }
}

/// The sign-in of one provider instance.
pub struct Flow {
    inner: Arc<Inner>,
}

impl Flow {
    pub fn new(
        instance: ProviderInstanceId,
        owner: Owner,
        sign_in: Arc<dyn SignIn>,
        env: Env,
    ) -> Self {
        let asked = CancellationToken::new();
        let inner = Arc::new(Inner {
            env,
            sign_in,
            deciding: tokio::sync::Mutex::new(()),
            shared: Mutex::new(Shared {
                instance,
                owner,
                operation: Operation::Idle,
                active: None,
                client: None,
                state: State::idle(None),
                watchers: Vec::new(),
                access: CancellationToken::new(),
            }),
            asked: asked.clone(),
            changes: TaskTracker::new(),
        });
        let asking = Arc::clone(&inner);
        let done = asked.drop_guard();
        tokio::spawn(async move {
            asking.refresh_methods().await;
            drop(done);
        });
        Self { inner }
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        lock(&self.inner.shared)
    }

    fn state(&self) -> Value {
        let shared = self.shared();
        shared.wire(&shared.state)
    }

    /// The attempt `id` if `client` started it and still has time.
    fn attempt(&self, client: &str, id: &str) -> Result<Arc<Attempt>, Refused> {
        let now = self.inner.env.clock.now_millis();
        let shared = self.shared();
        shared
            .active
            .as_ref()
            .filter(|attempt| {
                shared.operation == Operation::SigningIn
                    && attempt.client == client
                    && attempt.id == id
                    && now < attempt.expires_at
            })
            .cloned()
            .ok_or_else(|| {
                refused(
                    "respond",
                    "This sign-in is no longer active in this client.",
                )
            })
    }

    /// Puts credentials in place that were got elsewhere: `update` does it, once
    /// `stop` has ended the sessions that run on the present ones.
    pub async fn adopt(
        &self,
        update: impl Future<Output = Result<(), Refused>> + Send,
        stop: StopSessions,
    ) -> Result<Value, Refused> {
        let _change = self.inner.changes.token();
        {
            let _deciding = self.inner.deciding.lock().await;
            let mut shared = self.shared();
            if shared.operation != Operation::Idle {
                let detail = "Finish or cancel the existing sign-in first.";
                return Err(refused("import", detail));
            }
            shared.operation = Operation::Stopping;
        }
        let work = async {
            self.inner.stop_sessions(stop).await?;
            update.await?;
            self.inner.refresh_methods().await;
            Ok(())
        };
        // A panic must not leave the instance changing for ever.
        let result = AssertUnwindSafe(work).catch_unwind().await;
        let result =
            result.unwrap_or_else(|_| Err(refused("import", "Sign-in failed. Start again.")));
        let _deciding = self.inner.deciding.lock().await;
        let mut shared = self.shared();
        let (phase, message) = match &result {
            Ok(()) => (Phase::Succeeded, None),
            Err(error) => (Phase::Failed, Some(error.detail.clone())),
        };
        let state = State {
            phase,
            message,
            ..State::idle(shared.known_methods())
        };
        let wire = shared.wire(&state);
        if shared.operation == Operation::Stopping {
            shared.set(state);
            shared.settle();
        }
        result.map(|()| wire)
    }
}

#[async_trait]
impl Controls for Flow {
    fn is_changing(&self) -> bool {
        self.shared().operation != Operation::Idle
    }

    fn changing_words(&self) -> &'static str {
        "This provider's sign-in is changing. Try again after it finishes."
    }

    fn access(&self) -> CancellationToken {
        self.shared().access.clone()
    }

    async fn subscribe(&self, client: &str) -> States {
        self.inner.asked.cancelled().await;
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
        method: Option<String>,
        callback: Callback,
        stop: StopSessions,
    ) -> Result<Value, Refused> {
        let change = self.inner.changes.token();
        let _deciding = self.inner.deciding.lock().await;
        let id = self.inner.env.uuids.v4();
        let timeout = i64::try_from(TIMEOUT.as_millis()).unwrap_or(i64::MAX);
        let expires_at = self.inner.env.clock.now_millis().saturating_add(timeout);
        let mut shared = self.shared();
        if shared.operation == Operation::SigningIn
            && let Some(active) = &shared.active
            && active.client == client
        {
            return Ok(shared.wire(&shared.state));
        }
        if shared.operation != Operation::Idle {
            return Err(refused("start", "Provider setup is already in progress."));
        }
        let attempt = Arc::new(Attempt {
            id: id.clone(),
            callback,
            client: client.to_owned(),
            expires_at,
            flow: Arc::clone(&self.inner),
            stopped: CancellationToken::new(),
            ended: CancellationToken::new(),
            replies: Mutex::default(),
            responding: AtomicBool::new(false),
        });
        shared.operation = Operation::SigningIn;
        shared.active = Some(Arc::clone(&attempt));
        shared.client = Some(client.to_owned());
        shared.state = State {
            phase: Phase::Starting,
            flow_id: Some(id),
            expires_at: Some(iso(expires_at)),
            message: Some("Starting sign-in.".to_owned()),
            methods: shared.known_methods(),
            interaction: None,
        };
        shared.tell();
        let started = shared.wire(&shared.state);
        drop(shared);
        let inner = Arc::clone(&self.inner);
        let ended: DropGuard = attempt.ended.clone().drop_guard();
        tokio::spawn(async move {
            inner.run(&attempt, method, stop).await;
            drop((ended, change));
        });
        Ok(started)
    }

    async fn complete(&self, client: &str, id: &str, text: String) -> Result<Value, Refused> {
        let _deciding = self.inner.deciding.lock().await;
        let attempt = self.attempt(client, id)?;
        let takes = {
            let shared = self.shared();
            let interaction = shared.state.interaction.as_ref();
            shared.state.phase == Phase::Waiting
                && interaction.is_some_and(Interaction::takes_callback)
        };
        let nothing = || refused("complete", "This sign-in does not accept a redirect URL.");
        let given = takes.then_some(Given::Pasted(text)).ok_or_else(nothing)?;
        let answered = hand_over(&attempt, given).await.ok_or_else(nothing)?;
        // It fails when the attempt has moved on in between.
        answered.await.unwrap_or_else(|_| Err(nothing()))?;
        Ok(self.state())
    }

    async fn respond(
        &self,
        client: &str,
        id: &str,
        interaction: &str,
        given: Option<Given>,
    ) -> Result<Value, Refused> {
        let gone = || {
            refused(
                "respond",
                "This sign-in interaction is no longer available.",
            )
        };
        let deciding = self.inner.deciding.lock().await;
        let attempt = self.attempt(client, id)?;
        let given = {
            let shared = self.shared();
            let asked = shared.state.interaction.as_ref();
            let asked = asked.filter(|asked| asked.id() == interaction);
            given.filter(|given| {
                matches!(
                    (asked, given),
                    (Some(Interaction::Credentials { .. }), Given::Credentials(_))
                        | (Some(Interaction::Terminal { .. }), Given::Terminal { .. })
                        | (
                            Some(Interaction::Browser {
                                requires_consent: true,
                                ..
                            }),
                            Given::Consent(_)
                        )
                )
            })
        };
        let given = given.ok_or_else(gone)?;
        if attempt.responding.swap(true, Ordering::Relaxed) {
            return Err(refused(
                "respond",
                "A sign-in response is already in progress.",
            ));
        }
        let handed = hand_over(&attempt, given).await;
        // The attempt may be given up while the answer is looked at.
        drop(deciding);
        let answer = match handed {
            Some(answered) => answered.await.unwrap_or_else(|_| Err(gone())),
            None => Err(gone()),
        };
        attempt.responding.store(false, Ordering::Relaxed);
        answer?;
        Ok(self.state())
    }

    async fn cancel(&self, client: &str, id: &str) -> Result<Value, Refused> {
        let attempt = {
            let _deciding = self.inner.deciding.lock().await;
            let attempt = self.attempt(client, id)?;
            let mut shared = self.shared();
            shared.operation = Operation::Stopping;
            shared.state.phase = Phase::Cancelled;
            shared.state.interaction = None;
            shared.state.expires_at = None;
            shared.state.message = Some("Sign-in cancelled.".to_owned());
            shared.tell();
            shared.active = None;
            attempt
        };
        attempt.stopped.cancel();
        attempt.ended.cancelled().await;
        let _deciding = self.inner.deciding.lock().await;
        self.shared().settle();
        self.inner.sign_in.settled();
        Ok(self.state())
    }

    async fn logout(&self, stop: StopSessions) -> Result<Value, Refused> {
        let _change = self.inner.changes.token();
        let active = {
            let _deciding = self.inner.deciding.lock().await;
            let mut shared = self.shared();
            if !matches!(shared.operation, Operation::Idle | Operation::SigningIn) {
                return Err(refused("logout", "Provider setup is already stopping."));
            }
            shared.operation = Operation::Stopping;
            shared.active.take()
        };
        if let Some(attempt) = active {
            attempt.stopped.cancel();
            attempt.ended.cancelled().await;
        }
        let work = async {
            self.inner.stop_sessions(stop).await?;
            let message = self.inner.sign_in.logout().await?;
            if self.inner.sign_in.saves_accounts() {
                self.inner.refresh_methods().await;
            }
            Ok(message)
        };
        // A panic must not leave the instance changing for ever.
        let result = AssertUnwindSafe(work).catch_unwind().await;
        let result =
            result.unwrap_or_else(|_| Err(refused("logout", "Could not sign out. Try again.")));
        let _deciding = self.inner.deciding.lock().await;
        let mut shared = self.shared();
        let state = State {
            phase: if result.is_ok() {
                Phase::Idle
            } else {
                Phase::Failed
            },
            message: Some(match &result {
                Ok(message) => message.clone().unwrap_or_else(|| "Signed out.".to_owned()),
                Err(_) => "Could not sign out. Try again.".to_owned(),
            }),
            ..State::idle(shared.known_methods())
        };
        let wire = shared.wire(&state);
        if shared.operation == Operation::Stopping {
            shared.set(state);
            shared.settle();
        }
        drop(shared);
        self.inner.sign_in.settled();
        result.map(|_| wire)
    }

    async fn remove_method(&self, method: &str) -> Result<Value, Refused> {
        let _change = self.inner.changes.token();
        let _deciding = self.inner.deciding.lock().await;
        if !self.inner.sign_in.saves_accounts() {
            return Err(refused("removeMethod", NO_REMOVAL));
        }
        if self.shared().operation != Operation::Idle {
            let detail = "Finish or cancel the existing sign-in first.";
            return Err(refused("removeMethod", detail));
        }
        self.inner.sign_in.remove_method(method).await?;
        let methods = self.inner.sign_in.methods().await?;
        let mut shared = self.shared();
        shared.set(State::idle(Some(methods)));
        Ok(shared.wire(&shared.state))
    }

    async fn invalidate(&self) {
        let _deciding = self.inner.deciding.lock().await;
        let mut shared = self.shared();
        if shared.operation != Operation::Idle {
            return;
        }
        shared.withdraw_access();
        let state = State {
            message: Some("This provider's shared sign-in changed.".to_owned()),
            ..State::idle(shared.known_methods())
        };
        shared.set(state);
    }

    fn close(&self) -> BoxFuture<'static, ()> {
        let active = {
            let mut shared = self.shared();
            shared.operation = Operation::Closed;
            // What a terminal printed goes with the attempt.
            shared.state.interaction = None;
            shared.active.take()
        };
        if let Some(attempt) = active {
            attempt.stopped.cancel();
        }
        let changes = self.inner.changes.clone();
        changes.close();
        Box::pin(async move { changes.wait().await })
    }
}

/// Gives the attempt an answer to look at. `None`: it takes no more.
async fn hand_over(
    attempt: &Attempt,
    given: Given,
) -> Option<oneshot::Receiver<Result<(), Refused>>> {
    let replies = lock(&attempt.replies).clone()?;
    let (answer, answered) = oneshot::channel();
    replies.send(Reply { given, answer }).await.ok()?;
    Some(answered)
}

/// Epoch milliseconds as `Date.toISOString` writes them.
pub(crate) fn iso(millis: i64) -> String {
    talia_contracts::DateTimeUtc::from_epoch_millis(millis)
        .unwrap_or_default()
        .to_string()
}
