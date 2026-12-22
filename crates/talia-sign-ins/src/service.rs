//! Which instance's sign-in a call is about, and what else a change of
//! credentials concerns: other instances with the same login and the sessions
//! that run on it. Upstream's `ProviderAuthService.ts`.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use async_trait::async_trait;
use futures_util::FutureExt;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_antigravity::catalog::Catalogs;
use talia_antigravity::managed::{self, Runtimes};
use talia_antigravity::spawner::Leasing;
use talia_antigravity::spawner::Marked;
use talia_app::{Need, RpcError, RpcRequest, RpcSink, Streaming, Want};
use talia_claude_cli::Spawner;
use talia_contracts::OrchestrationV2ProviderSessionStatus as SessionStatus;
use talia_kernel::{
    Cause, Env, ProviderSnapshots, Reads, ReleaseReason, Sessions, SettingsReader, SignInGate,
    SignInPass, cause,
};
use talia_model::ProviderInstanceId;
use talia_provider::failure::UserFacing;
use talia_providers::Host;
use talia_providers::config::{self, CLAUDE, Instance};
use tokio_util::sync::CancellationToken;

use crate::OnChanged;
use crate::antigravity::{self, Agy};
use crate::claude::ClaudeSignIn;
use crate::codex::{self, CodexSignIn};
use crate::flow::{
    CallbackMode, Controls, Flow, Given, Owner, Refused, SignIn, StopSessions, refused,
};

/// Where the server settings come from.
pub type Settings = Arc<dyn Fn() -> Arc<talia_contracts::ServerSettings> + Send + Sync>;

/// What the server gives this crate.
#[derive(Clone)]
pub struct Deps {
    pub env: Env,
    pub host: Host,
    pub settings: Settings,
    pub reads: Arc<dyn Reads>,
    pub sessions: Arc<dyn Sessions>,
    pub snapshots: Option<Arc<dyn ProviderSnapshots>>,
    /// What Antigravity's accounts offer.
    pub catalogs: Arc<Catalogs>,
    /// The folder of the server's own `agy`, and what of it is in use.
    pub runtime: Option<(PathBuf, Arc<Runtimes>)>,
}

const CODEX: &str = "codex";
const ANTIGRAVITY: &str = "antigravity";

/// A driver that cannot sign in here yet. Nor can a Codex account whose login
/// the server would keep: the user's own must not be changed in its place.
fn is_unsupported(instance: &Instance) -> bool {
    match instance.driver() {
        CLAUDE | ANTIGRAVITY => false,
        CODEX => instance.config("setupMode").and_then(Value::as_str) == Some("managed"),
        _ => true,
    }
}

/// Instances with the same one share a login.
type Credentials = (Owner, String);

/// Says which they are now: a link to a login can come and go.
type Which = Arc<dyn Fn() -> Credentials + Send + Sync>;

struct Controller {
    /// As [`runtime`] leaves it.
    instance: Instance,
    credentials: Which,
    flow: Box<dyn Controls>,
}

impl Controller {
    fn credentials(&self) -> Credentials {
        (self.credentials)()
    }
}

#[derive(Default)]
struct Controllers {
    live: Vec<Arc<Controller>>,
    /// Logins that a controller which is gone may still change, each until its
    /// token ends.
    closing: Vec<(Credentials, CancellationToken)>,
}

impl Controllers {
    fn is_closing(&self, credentials: &Credentials) -> bool {
        let mut closing = self.closing.iter();
        closing.any(|(of, ended)| of == credentials && !ended.is_cancelled())
    }
}

/// An instance without what is only for showing it: a change of that does not
/// make it another one (`withoutPresentation`).
fn runtime(mut instance: Instance) -> Instance {
    instance.entry.display_name = None;
    instance.entry.accent_color = None;
    instance.entry.usage_access = None;
    instance
}

pub struct SignIns {
    /// For what a sign-in calls when it is over.
    this: Weak<Self>,
    deps: Deps,
    controllers: Mutex<Controllers>,
    /// Held while a call starts to change credentials, of whichever instance.
    changing: tokio::sync::Mutex<()>,
}

impl SignIns {
    pub fn new(deps: Deps) -> Arc<Self> {
        Arc::new_cyclic(|this| Self {
            this: Weak::clone(this),
            deps,
            controllers: Mutex::default(),
            changing: tokio::sync::Mutex::new(()),
        })
    }

    fn build(&self, instance: Instance) -> Option<Controller> {
        if is_unsupported(&instance) {
            return None;
        }
        let id = instance.id.clone();
        if instance.driver() == ANTIGRAVITY {
            return self.antigravity(instance);
        }
        let owner = Owner::Provider;
        let (credentials, sign_in): (Which, Arc<dyn SignIn>) = if instance.driver() == CLAUDE {
            let claude = talia_providers::claude_instance(&self.deps.host, &instance).ok()?;
            let key = claude.continuation_key();
            let credentials: Which = Arc::new(move || (owner, key.clone()));
            let sign_in = ClaudeSignIn {
                binary: claude.settings.binary_path,
                env: claude.env,
                home: claude.places.home,
                clock: Arc::clone(&self.deps.env.clock),
                on_changed: self.on_changed(&id, &credentials),
            };
            (credentials, Arc::new(sign_in))
        } else {
            let entry = serde_json::to_value(&instance.entry).ok()?;
            let (settings, variables) = talia_codex::settings::parse_instance(&entry).ok()?;
            let (env, home) = (&self.deps.host.env, self.home());
            let codex = talia_codex::settings::Instance::new(settings, &variables, env, &home);
            let home = codex.home.clone();
            let credentials: Which = Arc::new(move || (owner, codex::login_key(&home)));
            let sign_in = CodexSignIn {
                instance: codex,
                env: self.deps.env.clone(),
                on_changed: self.on_changed(&id, &credentials),
            };
            (credentials, Arc::new(sign_in))
        };
        let flow = Flow::new(id, owner, sign_in, self.deps.env.clone());
        Some(Controller {
            instance,
            credentials,
            flow: Box::new(flow),
        })
    }

    fn home(&self) -> PathBuf {
        let home = self.deps.host.env.get(OsStr::new("HOME"));
        let home = home.map(PathBuf::from).or_else(std::env::home_dir);
        home.unwrap_or_default()
    }

    fn antigravity(&self, instance: Instance) -> Option<Controller> {
        let id = instance.id.clone();
        let entry = serde_json::to_value(&instance.entry).ok()?;
        let Host { env, state_dir, .. } = &self.deps.host;
        let own = talia_antigravity::launch::Instance::read(
            id.as_str(),
            &entry,
            env,
            &self.home(),
            state_dir,
        );
        let mut own = own.ok()?;
        let mut spawner: Arc<dyn Spawner> = Arc::new(Marked(Arc::clone(&self.deps.env.uuids)));
        // The server's own `agy` signs in too, and is not removed while it does.
        if let Some((directory, runtimes)) = &self.deps.runtime {
            let clock = Arc::clone(&self.deps.env.clock);
            own = own.with_runtime(directory.clone(), Arc::clone(runtimes), clock);
            spawner = Arc::new(Leasing {
                inner: spawner,
                runtimes: Arc::clone(runtimes),
            });
        }
        let own = Arc::new(own);
        // The login is in the instance's own profile.
        let key = format!("antigravity:{}", own.profile.display());
        let credentials: Which = Arc::new(move || (Owner::Provider, key.clone()));
        let catalog = self.deps.catalogs.of(id.as_str(), &own);
        let agy = Agy {
            catalog: Arc::clone(&catalog),
            instance: own,
            spawner,
            clock: Arc::clone(&self.deps.env.clock),
            on_changed: self.on_changed(&id, &credentials),
        };
        let flow = antigravity::Flow::new(id, Arc::new(agy), self.deps.env.clone());
        catalog.on_session(flow.session_opened());
        Some(Controller {
            instance,
            credentials,
            flow: Box::new(flow),
        })
    }

    /// Has the account read again of the instance and of all that share its login.
    fn on_changed(&self, id: &ProviderInstanceId, credentials: &Which) -> OnChanged {
        let (this, id, credentials) =
            (Weak::clone(&self.this), id.clone(), Arc::clone(credentials));
        Arc::new(move || {
            let (this, id, credentials) = (Weak::clone(&this), id.clone(), credentials());
            Box::pin(async move {
                let Some(this) = this.upgrade() else { return };
                let Some(snapshots) = &this.deps.snapshots else {
                    return;
                };
                // Of the controllers there are: the instance itself may be gone.
                let live = this.locked().live.clone();
                let others = live
                    .iter()
                    .filter(|other| other.credentials() == credentials);
                let mut concerned = HashSet::from([id]);
                concerned.extend(others.map(|other| other.instance.id.clone()));
                let checks = concerned.iter().map(|one| snapshots.account_changed(one));
                futures_util::future::join_all(checks).await;
            })
        })
    }

    /// The controllers of the instances as the settings have them now. One whose
    /// entry has changed is another instance: its sign-in ends.
    pub fn follow_settings(&self) {
        self.controllers();
    }

    fn controllers(&self) -> Vec<Arc<Controller>> {
        self.up_to_date().live.clone()
    }

    fn up_to_date(&self) -> MutexGuard<'_, Controllers> {
        let mut controllers = self.locked();
        // Read under the lock: older ones would bring back an instance that is
        // gone and end the sign-in of the present one.
        let instances = config::instances(&(self.deps.settings)());
        let mut before = std::mem::take(&mut controllers.live);
        for instance in instances {
            let instance = runtime(instance);
            let kept = before.iter().position(|kept| kept.instance == instance);
            let controller = match kept {
                Some(at) => Some(before.swap_remove(at)),
                None => self.build(instance).map(Arc::new),
            };
            controllers.live.extend(controller);
        }
        controllers
            .closing
            .retain(|(_, ended)| !ended.is_cancelled());
        for gone in before {
            let mut close = gone.flow.close();
            if close.as_mut().now_or_never().is_some() {
                continue;
            }
            let ended = CancellationToken::new();
            let closing = (gone.credentials(), ended.clone());
            controllers.closing.push(closing);
            let ended = ended.drop_guard();
            tokio::spawn(async move {
                close.await;
                drop(ended);
            });
        }
        controllers
    }

    fn locked(&self) -> MutexGuard<'_, Controllers> {
        self.controllers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn controller(
        &self,
        id: &ProviderInstanceId,
        operation: &'static str,
    ) -> Result<Arc<Controller>, Refused> {
        let mut controllers = self.controllers().into_iter();
        if let Some(found) = controllers.find(|found| &found.instance.id == id) {
            return Ok(found);
        }
        Err(refused(
            operation,
            if self.is_built_without(id) {
                "This provider does not support sign-in in T3 Code."
            } else {
                "This provider instance is no longer available."
            },
        ))
    }

    /// Whether the instance is there, of a driver that cannot sign in here.
    fn is_built_without(&self, id: &ProviderInstanceId) -> bool {
        let instances = config::instances(&(self.deps.settings)());
        let instance = instances.iter().find(|instance| &instance.id == id);
        instance.is_some_and(is_unsupported)
    }

    fn sharing(&self, credentials: &Credentials) -> Vec<Arc<Controller>> {
        let mut controllers = self.controllers();
        controllers.retain(|other| &other.credentials() == credentials);
        controllers
    }

    fn check_shared(
        &self,
        controller: &Controller,
        operation: &'static str,
    ) -> Result<(), Refused> {
        let credentials = controller.credentials();
        let controllers = self.up_to_date();
        if controllers.is_closing(&credentials) {
            return Err(refused(operation, controller.flow.changing_words()));
        }
        if controllers.live.iter().any(|other| {
            other.credentials() == credentials
                && other.instance.id != controller.instance.id
                && other.flow.is_changing()
        }) {
            return Err(refused(
                operation,
                "Another provider instance is changing this shared sign-in. Finish or cancel it first.",
            ));
        }
        Ok(())
    }

    /// Ends every session that runs on the credentials of `controller`. What a
    /// thread is set to use may be another instance by now, so the sessions say.
    async fn stop_sessions(&self, controller: &Controller) -> Result<(), Refused> {
        const NOT_READ: &str = "Could not read the provider's active sessions. Try again.";
        const NOT_STOPPED: &str = "Could not stop all sessions for this provider. Try again.";
        let failed = |detail| refused("stopSessions", detail);
        let credentials = controller.credentials();
        let sharing = || {
            let sharing = self.sharing(&credentials).into_iter();
            sharing.map(|other| other.instance.id.clone())
        };
        let mut affected: HashSet<ProviderInstanceId> = sharing().collect();
        affected.insert(controller.instance.id.clone());
        let threads = self.deps.reads.threads_to_recover().await;
        let threads = threads.map_err(|_| failed(NOT_READ))?;
        let mut released = HashSet::new();
        for thread in threads {
            let records = self.deps.reads.recovery_records(&thread).await;
            for session in records.map_err(|_| failed(NOT_STOPPED))?.provider_sessions {
                let over = matches!(
                    session.status,
                    SessionStatus::Stopped | SessionStatus::Error
                );
                if over
                    || !affected.contains(&session.provider_instance_id)
                    || released.contains(&session.id)
                {
                    continue;
                }
                let detail = Some("Provider sign-in changed.".to_owned());
                let release =
                    self.deps
                        .sessions
                        .release(&session.id, ReleaseReason::ManualShutdown, detail);
                release.await.map_err(|_| failed(NOT_STOPPED))?;
                released.insert(session.id);
            }
        }
        for other in self.sharing(&credentials) {
            if other.instance.id != controller.instance.id {
                other.flow.invalidate().await;
            }
        }
        Ok(())
    }

    fn stopping(self: &Arc<Self>, controller: &Arc<Controller>) -> StopSessions {
        let (this, controller) = (Arc::clone(self), Arc::clone(controller));
        Box::pin(async move { this.stop_sessions(&controller).await })
    }

    async fn call(self: Arc<Self>, input: Call) -> Result<Value, Refused> {
        let Call {
            name,
            instance,
            client,
            payload,
        } = input;
        let text = |key: &str| payload[key].as_str().map(str::to_owned);
        let flow_id = text("flowId").unwrap_or_default();
        // Upstream lets one call at a time begin to change credentials.
        let changes = matches!(name, "start" | "logout" | "removeMethod");
        let _changing = if changes {
            Some(self.changing.lock().await)
        } else {
            None
        };
        let controller = self.controller(&instance, name)?;
        if changes {
            self.check_shared(&controller, name)?;
        }
        let flow = &controller.flow;
        match name {
            "start" => {
                let mode = match payload["callbackMode"].as_str() {
                    Some("server") => Some(CallbackMode::Server),
                    Some(_) => Some(CallbackMode::Client),
                    None => None,
                };
                let stop = self.stopping(&controller);
                flow.start(&client, text("methodId"), mode, stop).await
            }
            "respond" => {
                let interaction = text("interactionId").unwrap_or_default();
                let given = given(&payload["response"]);
                flow.respond(&client, &flow_id, &interaction, given).await
            }
            "complete" => {
                let pasted = text("callbackUrl").unwrap_or_default();
                flow.complete(&client, &flow_id, pasted).await
            }
            "cancel" => flow.cancel(&client, &flow_id).await,
            "logout" => flow.logout(self.stopping(&controller)).await,
            _ => Err(refused(
                "removeMethod",
                "This provider does not support removing saved sign-in methods.",
            )),
        }
    }

    /// Ends every sign-in that runs, and what it started.
    pub async fn close(&self) {
        let Controllers { live, closing } = std::mem::take(&mut *self.locked());
        futures_util::future::join_all(live.iter().map(|one| one.flow.close())).await;
        futures_util::future::join_all(closing.iter().map(|(_, ended)| ended.cancelled())).await;
    }
}

impl SignInGate for SignIns {
    fn admit(&self, id: &ProviderInstanceId) -> Result<SignInPass, Cause> {
        let changing = |controller: &Controller| {
            let words = controller.flow.changing_words();
            Err(cause(UserFacing(words.to_owned())))
        };
        let (controllers, own, credentials) = {
            let controllers = self.up_to_date();
            let own = controllers.live.iter().find(|own| &own.instance.id == id);
            let Some(own) = own.cloned() else {
                return Ok(SignInPass::default());
            };
            let credentials = own.credentials();
            if controllers.is_closing(&credentials) {
                return changing(&own);
            }
            (controllers.live.clone(), own, credentials)
        };
        let sharing = controllers.iter().filter(|other| {
            other.instance.id == own.instance.id || other.credentials() == credentials
        });
        let mut pass = SignInPass::default();
        for controller in sharing {
            // Taken before it is asked, so that a change that begins in between
            // withdraws it.
            pass.0.push(controller.flow.access());
            if controller.flow.is_changing() {
                return changing(controller);
            }
        }
        Ok(pass)
    }
}

/// One `provider.auth.*` call.
struct Call {
    name: &'static str,
    instance: ProviderInstanceId,
    /// Of whom: the client session.
    client: String,
    /// May hold a code or a password.
    payload: Value,
}

/// Of `ProviderAuthResponse` what some sign-in here asks for.
fn given(response: &Value) -> Option<Given> {
    if response["type"] != "credentials" {
        return None;
    }
    let values = BTreeMap::deserialize(&response["values"]).ok()?;
    Some(Given::Credentials(values))
}

/// `ProviderSetupError`.
fn failure(instance: &Value, error: Refused) -> RpcError {
    RpcError::Fail(json!({
        "_tag": "ProviderSetupError",
        "instanceId": instance,
        "operation": error.operation,
        "detail": error.detail,
    }))
}

fn instance_of(payload: &Value) -> Result<ProviderInstanceId, RpcError> {
    let id = payload["instanceId"].as_str().unwrap_or_default();
    id.parse()
        .map_err(|_| RpcError::Die("The call names no provider instance.".to_owned()))
}

/// The service, once every feature has registered.
#[derive(Clone)]
pub struct Source(pub Arc<dyn Fn() -> Arc<SignIns> + Send + Sync>);

/// The one-shot methods, by the last part of their name.
pub const CALLS: [&str; 6] = [
    "start",
    "respond",
    "complete",
    "cancel",
    "removeMethod",
    "logout",
];

pub async fn answer(
    source: Source,
    name: &'static str,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let instance = instance_of(&request.payload)?;
    let shown = json!(instance);
    let call = Call {
        name,
        instance,
        client: request.session.session_id.clone(),
        payload: request.payload,
    };
    // On its own: a client that leaves does not stop a change halfway.
    let done = tokio::spawn((source.0)().call(call)).await;
    done.map_err(|_| RpcError::Die("The sign-in ended unexpectedly.".to_owned()))?
        .map_err(|error| failure(&shown, error))
}

/// `provider.auth.subscribe`.
pub struct Subscribe {
    pub source: Source,
    pub settings: Want<dyn SettingsReader>,
}

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        use futures_util::StreamExt;

        let instance = instance_of(&request.payload)?;
        let sign_ins = (self.source.0)();
        let client = &request.session.session_id;
        let mut changes = match self.settings.get() {
            Some(settings) => settings.changes(),
            None => Box::pin(futures_util::stream::pending()),
        };
        let find = || match sign_ins.controller(&instance, "subscribe") {
            Ok(controller) => Ok(Some(controller)),
            Err(_) if sign_ins.is_built_without(&instance) => Ok(None),
            Err(error) => Err(failure(&json!(instance), error)),
        };
        let mut controller = find()?;
        loop {
            let mut states = match &controller {
                Some(controller) => Some(controller.flow.subscribe(client).await),
                None => {
                    // Upstream has a sign-in here. The empty list tells the app
                    // that there is none on this server.
                    let nothing = json!({
                        "instanceId": instance, "phase": "idle", "flowId": null,
                        "authorizationUrl": null, "expiresAt": null, "message": null,
                        "methods": [], "interaction": null, "credentialOwner": "provider",
                    });
                    sink.send(vec![nothing]).await?;
                    None
                }
            };
            loop {
                let state = async {
                    match states.as_mut() {
                        // None once the instance is another one, which the
                        // settings are about to say.
                        Some(states) => match states.recv().await {
                            Some(state) => state,
                            None => std::future::pending().await,
                        },
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    state = state => sink.send(vec![state]).await?,
                    Some(()) = changes.next() => {
                        let next = find()?;
                        let same = match (&controller, &next) {
                            (Some(before), Some(next)) => Arc::ptr_eq(before, next),
                            (None, None) => true,
                            _ => false,
                        };
                        if !same {
                            controller = next;
                            break;
                        }
                    }
                    () = request.cancelled.cancelled() => return Ok(()),
                }
            }
        }
    }
}

/// What [`Deps`] is made of once every feature has registered.
pub struct Needs {
    pub env: Need<Env>,
    pub options: Need<talia_app::ServerOptions>,
    pub reads: Need<dyn Reads>,
    pub sessions: Need<dyn Sessions>,
    pub settings: Want<dyn SettingsReader>,
    pub snapshots: Want<dyn ProviderSnapshots>,
    pub catalogs: Want<Catalogs>,
    pub runtimes: Want<Runtimes>,
}

impl Needs {
    pub fn deps(&self) -> Deps {
        let settings = self.settings.clone();
        Deps {
            env: (**self.env.get()).clone(),
            host: Host::current(self.options.get().state_dir.clone()),
            settings: Arc::new(move || match settings.get() {
                Some(settings) => settings.current(),
                None => Arc::new(config::default_settings()),
            }),
            reads: Arc::clone(self.reads.get()),
            sessions: Arc::clone(self.sessions.get()),
            snapshots: self.snapshots.get().cloned(),
            catalogs: self.catalogs.get().cloned().unwrap_or_default(),
            runtime: self.runtimes.get().map(|runtimes| {
                let directory = managed::directory(&self.options.get().base_dir);
                (directory, Arc::clone(runtimes))
            }),
        }
    }
}
