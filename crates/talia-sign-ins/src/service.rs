//! Which instance's sign-in a call is about, and what else a change of
//! credentials concerns: other instances with the same login and the sessions
//! that run on it. Upstream's `ProviderAuthService.ts`.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_acp_registry::accounts::{Accounts, agent_key};
use talia_acp_registry::refusal::Refusal;
use talia_antigravity::catalog::Catalogs;
use talia_antigravity::managed::{self, Runtimes};
use talia_antigravity::spawner::Leasing;
use talia_antigravity::spawner::Marked;
use talia_app::{DevWeb, Need, RpcError, RpcRequest, RpcSink, Streaming, Want};
use talia_claude_cli::Spawner;
use talia_codex::managed::{self as managed_codex, Login, Logins, Programs};
use talia_codex::settings::NOT_YET;
use talia_contracts::OrchestrationV2ProviderSessionStatus as SessionStatus;
use talia_contracts_rpc::AcpRegistryOperationErrorReason as Reason;
use talia_kernel::{
    Cause, Env, ProviderSnapshots, Reads, ReleaseReason, SecretReader, Sessions, SettingsReader,
    SignInGate, SignInPass, cause,
};
use talia_model::ProviderInstanceId;
use talia_prims::{Random, SystemRandom, js};
use talia_provider::failure::UserFacing;
use talia_providers::Host;
use talia_providers::config::{self, CLAUDE, Instance};
use tokio_util::sync::CancellationToken;

use crate::OnChanged;
use crate::acp::AcpSignIn;
use crate::antigravity::{self, Agy};
use crate::chatgpt::broker::{Access, Broker};
use crate::chatgpt::secrets::{Folder, Memory, Secrets};
use crate::chatgpt::{self, Account, ChatGptSignIn, Registration, Transferred, token};
use crate::claude::ClaudeSignIn;
use crate::codex::{self, CodexSignIn};
use crate::credits::{self, Redemptions};
use crate::flow::{
    Callback, CallbackMode, Controls, Flow, Given, Owner, Refused, SignIn, StopSessions, refused,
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
    /// What the agents that a person added over ACP lend for signing in.
    pub acp: Option<Arc<Accounts>>,
    /// Reads the secrets an instance names.
    pub secrets: Option<Arc<dyn SecretReader>>,
    /// The folder of the server's own `agy`, and what of it is in use.
    pub runtime: Option<(PathBuf, Arc<Runtimes>)>,
    pub chatgpt: ChatGpt,
}

/// For the ChatGPT accounts whose login the server keeps.
#[derive(Clone)]
pub struct ChatGpt {
    /// Whether there is somebody to install a `codex` that can run with them. If
    /// not, none is offered.
    pub is_used: bool,
    pub place: chatgpt::Place,
    pub random: Arc<dyn Random>,
    /// Empty if it could not be read: then none is offered either.
    pub environment_id: String,
    /// The app on this server.
    pub origin: String,
    /// This program, which `codex` runs for its tokens
    /// ([`token::run`](chatgpt::token::run)).
    pub program: PathBuf,
}

/// Where `codex` asks for tokens. It opens with the first account that is used.
#[derive(Default)]
enum Listening {
    #[default]
    NotYet,
    Open(Broker),
    Over,
}

const CODEX: &str = "codex";
const ANTIGRAVITY: &str = "antigravity";
const ONLY_A_PERSON: &str =
    "Only a person can sign out of a provider from chat. Sign out in Settings.";
const ACP: &str = talia_acp_registry::DRIVER;

/// What is missing for an instance to sign in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lacks {
    Driver,
    /// Its login could be kept, but nothing runs with it.
    Runtime,
}

/// A Codex account whose login the server keeps. The user's own is never changed
/// in its place.
fn is_managed(instance: &Instance) -> bool {
    instance.driver() == CODEX
        && instance.config("setupMode").and_then(Value::as_str) == Some("managed")
}

/// The variable that says where a CLI keeps its sign-in, when a secret names it
/// and no setting says where instead. It is not read here, and without it
/// signing in or out would act on the main account.
fn hidden_home(instance: &Instance) -> Option<&'static str> {
    let (name, settings) = match instance.driver() {
        CLAUDE => ("CLAUDE_CONFIG_DIR", &["homePath"][..]),
        CODEX if !is_managed(instance) => ("CODEX_HOME", &["homePath", "shadowHomePath"][..]),
        _ => return None,
    };
    let set = |key: &&str| {
        let value = instance.config(key).and_then(Value::as_str);
        value.is_some_and(|value| !js::trim(value).is_empty())
    };
    let variables = instance.entry.environment.iter().flatten();
    // The last of one name counts.
    let variable = variables
        .rev()
        .find(|variable| variable.name.as_str() == name)?;
    (variable.secret.is_some() && !settings.iter().any(set)).then_some(name)
}

fn refuse_hidden_home(instance: &Instance, operation: &'static str) -> Result<(), Refused> {
    let Some(name) = hidden_home(instance) else {
        return Ok(());
    };
    Err(refused(
        operation,
        format!(
            "{name} is kept in a secret provider, so signing in or out here would act on the main account. Set the home path in the provider's settings instead."
        ),
    ))
}

/// Instances with the same one share a login.
type Credentials = (Owner, String);

/// Says which they are now: a link to a login can come and go.
type Which = Arc<dyn Fn() -> Credentials + Send + Sync>;

struct Controller {
    /// As [`runtime`] leaves it.
    instance: Instance,
    credentials: Which,
    flow: Arc<dyn Controls>,
    chatgpt: Option<Managed>,
}

/// What a login that the server keeps can do beside signing in and out.
struct Managed {
    account: Arc<Account>,
    flow: Arc<Flow>,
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
    /// The logins that the server keeps, by instance. All that use one take it
    /// from here, so that they take turns.
    accounts: Mutex<BTreeMap<ProviderInstanceId, Arc<Account>>>,
    broker: tokio::sync::Mutex<Listening>,
    redemptions: Redemptions,
    /// Held while a call starts to change credentials, of whichever instance.
    changing: tokio::sync::Mutex<()>,
}

impl SignIns {
    pub fn new(deps: Deps) -> Arc<Self> {
        Arc::new_cyclic(|this| Self {
            this: Weak::clone(this),
            deps,
            controllers: Mutex::default(),
            accounts: Mutex::default(),
            broker: tokio::sync::Mutex::default(),
            redemptions: Redemptions::default(),
            changing: tokio::sync::Mutex::new(()),
        })
    }

    /// Why an instance cannot sign in here yet.
    fn lacks(&self, instance: &Instance) -> Option<Lacks> {
        let ChatGpt {
            is_used,
            environment_id,
            ..
        } = &self.deps.chatgpt;
        let is_acp = instance.driver() == ACP && self.deps.acp.is_some();
        if !is_acp && !matches!(instance.driver(), CLAUDE | ANTIGRAVITY | CODEX) {
            return Some(Lacks::Driver);
        }
        let is_offered = *is_used && !environment_id.is_empty();
        (is_managed(instance) && !is_offered).then_some(Lacks::Runtime)
    }

    fn build(&self, instance: Instance) -> Option<Controller> {
        if self.lacks(&instance).is_some() {
            return None;
        }
        let id = instance.id.clone();
        if instance.driver() == ANTIGRAVITY {
            return self.antigravity(instance);
        }
        if instance.driver() == ACP {
            return self.acp(instance);
        }
        if is_managed(&instance) {
            return Some(self.managed(instance));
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
                watcher: crate::claude::system_watcher,
            };
            (credentials, Arc::new(sign_in))
        } else {
            let codex = self.codex(&instance)?;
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
            flow: Arc::new(flow),
            chatgpt: None,
        })
    }

    fn codex(&self, instance: &Instance) -> Option<talia_codex::settings::Instance> {
        let entry = serde_json::to_value(&instance.entry).ok()?;
        let (settings, variables) = talia_codex::settings::parse_instance(&entry).ok()?;
        let (env, home) = (&self.deps.host.env, self.home());
        let codex = talia_codex::settings::Instance::new(settings, &variables, env, &home);
        Some(codex)
    }

    /// Uses up a reset of its limits that the account of an instance has banked.
    async fn consume_reset_credit(&self, id: &ProviderInstanceId) -> Result<Value, Refused> {
        let failed = credits::failed;
        let instances = config::instances(&(self.deps.settings)());
        let instance = instances.into_iter().find(|instance| &instance.id == id);
        let instance = instance.ok_or_else(|| failed("Provider instance not found."))?;
        if !instance.enabled() {
            return Err(failed("This provider is disabled."));
        }
        // Claude's credits are not read yet, so there is none to be used.
        if instance.driver() == CLAUDE {
            return Ok(json!({"outcome": "noCredit"}));
        }
        refuse_hidden_home(&instance, "consumeResetCredit")?;
        let codex = Some(&instance).filter(|one| one.driver() == CODEX && !is_managed(one));
        let codex = codex.and_then(|instance| self.codex(instance));
        let codex = codex.ok_or_else(|| failed("This provider does not bank reset credits."))?;
        let env = &self.deps.env;
        let outcome = self.redemptions.with_codex(&codex, env).await?;
        if let Some(snapshots) = &self.deps.snapshots
            && !credits::confirm(&outcome, id, &**snapshots, env).await
        {
            return Err(failed(
                "The reset was applied, but Codex could not confirm the new limits. Refresh to check.",
            ));
        }
        Ok(json!({"outcome": outcome}))
    }

    /// The login that the server keeps for the instance `id`.
    pub fn chatgpt_account(&self, id: &ProviderInstanceId) -> Arc<Account> {
        let mut accounts = self.accounts.lock().unwrap_or_else(PoisonError::into_inner);
        let account = accounts.entry(id.clone()).or_insert_with(|| {
            let secrets = Folder {
                path: self.deps.host.state_dir.join("secrets"),
                uuids: Arc::clone(&self.deps.env.uuids),
            };
            let environment = self.deps.chatgpt.environment_id.clone();
            let back = format!("{}/welcome", self.deps.chatgpt.origin);
            Account::new(
                id.as_str(),
                self.parts(Arc::new(secrets), environment, back),
            )
        });
        Arc::clone(account)
    }

    /// The path of the socket for tokens.
    async fn token_endpoint(&self) -> std::io::Result<String> {
        let mut broker = self.broker.lock().await;
        match &*broker {
            Listening::Open(broker) => return Ok(broker.endpoint().to_owned()),
            Listening::Over => return Err(std::io::ErrorKind::BrokenPipe.into()),
            Listening::NotYet => {}
        }
        let this = Weak::clone(&self.this);
        let access: Access = Arc::new(move |id, key| {
            let this = Weak::clone(&this);
            Box::pin(async move {
                let account = this.upgrade()?.chatgpt_account(&id);
                let credentials = account.access(Some(key)).await.ok()?;
                Some(credentials.access_token)
            })
        });
        let ChatGpt {
            environment_id,
            random,
            ..
        } = &self.deps.chatgpt;
        let parents = vec![std::env::temp_dir(), "/tmp".into()];
        let env = self.deps.env.clone();
        let opened = Broker::open(parents, environment_id.clone(), env, &**random, access).await?;
        let endpoint = opened.endpoint().to_owned();
        *broker = Listening::Open(opened);
        Ok(endpoint)
    }

    /// With what `codex` runs for the account that the server keeps for `id`.
    /// Its token is renewed first if it is about to end.
    pub async fn codex_login(&self, id: &ProviderInstanceId) -> Result<Login, Refused> {
        // Before the token: a renewal is of no use without it.
        let endpoint = self.token_endpoint().await.map_err(|error| {
            tracing::warn!(%error, "no socket for the tokens of ChatGPT accounts");
            let detail =
                "Could not prepare the private managed Codex token listener. Restart T3 and retry.";
            refused("runtime", detail)
        })?;
        let key = self.chatgpt_account(id).access(None).await?.key();
        let ChatGpt {
            environment_id,
            program,
            ..
        } = &self.deps.chatgpt;
        let timeout_ms = token::COMMAND_TIMEOUT.as_secs() * 1000;
        Ok(Login {
            command: program.display().to_string(),
            args: token::arguments(&endpoint, id, environment_id, &key),
            key,
            timeout_ms,
        })
    }

    fn parts(
        &self,
        secrets: Arc<dyn Secrets>,
        environment_id: String,
        return_url: String,
    ) -> chatgpt::Parts {
        let ChatGpt { place, random, .. } = &self.deps.chatgpt;
        chatgpt::Parts {
            secrets,
            place: place.clone(),
            env: self.deps.env.clone(),
            random: Arc::clone(random),
            environment_id,
            default_return_url: Some(return_url),
        }
    }

    fn managed(&self, instance: Instance) -> Controller {
        let id = instance.id.clone();
        let account = self.chatgpt_account(&id);
        let key = account.binding().to_owned();
        let credentials: Which = Arc::new(move || (Owner::T3, key.clone()));
        let sign_in = ChatGptSignIn {
            account: Arc::clone(&account),
            hint: None,
            on_changed: self.on_changed(&id, &credentials),
        };
        let flow = Flow::new(id, Owner::T3, Arc::new(sign_in), self.deps.env.clone());
        let flow = Arc::new(flow);
        Controller {
            instance,
            credentials,
            flow: Arc::clone(&flow) as Arc<dyn Controls>,
            chatgpt: Some(Managed { account, flow }),
        }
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
            flow: Arc::new(flow),
            chatgpt: None,
        })
    }

    fn acp(&self, instance: Instance) -> Option<Controller> {
        let accounts = Arc::clone(self.deps.acp.as_ref()?);
        let id = instance.id.clone();
        let entry = serde_json::to_value(&instance.entry).ok()?;
        let own = accounts.instance(&entry).ok()?;
        // The protocol does not say where a login is kept, so the instances of
        // one agent are taken to share it.
        let key = format!("acp:{}", agent_key(id.as_str(), &own));
        let credentials: Which = Arc::new(move || (Owner::Provider, key.clone()));
        let sign_in = AcpSignIn {
            accounts,
            id: id.to_string(),
            instance: own,
            entry,
            secrets: self.deps.secrets.clone(),
            env: self.deps.env.clone(),
            on_changed: self.on_changed(&id, &credentials),
        };
        let flow = Flow::new(
            id,
            Owner::Provider,
            Arc::new(sign_in),
            self.deps.env.clone(),
        );
        Some(Controller {
            instance,
            credentials,
            flow: Arc::new(flow),
            chatgpt: None,
        })
    }

    /// Only Antigravity has a sign-out that is typed (`isLogoutPrompt`).
    fn has_typed_sign_out(&self, id: &ProviderInstanceId) -> bool {
        let mut live = self.controllers().into_iter();
        live.any(|own| &own.instance.id == id && own.instance.driver() == ANTIGRAVITY)
    }

    /// Whether `id` still had one when its turn came.
    async fn log_out_as_typed(self: Arc<Self>, id: ProviderInstanceId) -> Result<bool, Refused> {
        let _changing = self.changing.lock().await;
        let controller = self.controller(&id, "logout")?;
        if !self.has_typed_sign_out(&id) {
            return Ok(false);
        }
        self.check_shared(&controller, "logout")?;
        controller.flow.logout(self.stopping(&controller)).await?;
        Ok(true)
    }

    /// `server.logoutAcpRegistry`: the sign-out of `provider.auth.logout` for an
    /// agent that says it has one.
    pub async fn log_out_acp(
        self: Arc<Self>,
        id: ProviderInstanceId,
        client: String,
    ) -> Result<Value, Refusal> {
        let instances = config::instances(&(self.deps.settings)());
        let Some(instance) = instances.iter().find(|instance| instance.id == id) else {
            return Err(Refusal::new(
                Reason::InstanceNotFound,
                format!("Provider instance {id} was not found."),
            ));
        };
        if instance.driver() != ACP {
            return Err(Refusal::new(
                Reason::SessionListUnsupported,
                format!("Provider instance {id} does not expose ACP session management."),
            ));
        }
        let snapshots = self.deps.snapshots.clone();
        let current = snapshots.iter().flat_map(|snapshots| snapshots.current());
        let mut current = current.filter_map(|shown| serde_json::to_value(shown).ok());
        let can = current
            .any(|shown| shown["instanceId"] == id.as_str() && shown["auth"]["canLogout"] == true);
        if !can {
            return Err(Refusal::new(
                Reason::LogoutUnsupported,
                "The ACP agent does not advertise logout.",
            ));
        }
        let call = Call {
            name: "logout",
            instance: id.clone(),
            client,
            payload: json!({}),
        };
        Arc::clone(&self).call(call).await.map_err(|_| {
            Refusal::new(Reason::LogoutFailed, "Could not sign out of the ACP agent.")
        })?;
        if let Some(snapshots) = snapshots {
            snapshots.refresh(&id).await;
        }
        Ok(json!({"loggedOut": true}))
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
            match self.is_built_without(id) {
                Some(Lacks::Driver) => "This provider does not support sign-in in T3 Code.",
                Some(Lacks::Runtime) => NOT_YET,
                None => "This provider instance is no longer available.",
            },
        ))
    }

    /// Why the instance, which is there, cannot sign in here.
    fn is_built_without(&self, id: &ProviderInstanceId) -> Option<Lacks> {
        let instances = config::instances(&(self.deps.settings)());
        let instance = instances.iter().find(|instance| &instance.id == id);
        instance.and_then(|instance| self.lacks(instance))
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
        let changes = matches!(name, "start" | "logout" | "removeMethod" | "import");
        let _changing = if changes {
            Some(self.changing.lock().await)
        } else {
            None
        };
        let controller = self.controller(&instance, name)?;
        if changes {
            // Upstream names an import so.
            let operation = if name == "import" { "start" } else { name };
            refuse_hidden_home(&controller.instance, operation)?;
            self.check_shared(&controller, operation)?;
        }
        let flow = &controller.flow;
        match name {
            "start" => {
                let mode = match payload["callbackMode"].as_str() {
                    Some("server") => Some(CallbackMode::Server),
                    Some(_) => Some(CallbackMode::Client),
                    None => None,
                };
                let return_url = text("returnUrl");
                let callback = Callback { mode, return_url };
                let stop = self.stopping(&controller);
                flow.start(&client, text("methodId"), callback, stop).await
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
            "removeMethod" => {
                let method = text("methodId").unwrap_or_default();
                flow.remove_method(&method).await
            }
            "export" => {
                let chatgpt = controller
                    .chatgpt
                    .as_ref()
                    .ok_or_else(|| no_transfer(name))?;
                let method = text("methodId").unwrap_or_default();
                let profile = chatgpt.account.reconnect_profile(&method).await?;
                Ok(json!(profile))
            }
            _ => {
                let chatgpt = controller
                    .chatgpt
                    .as_ref()
                    .ok_or_else(|| no_transfer(name))?;
                let profile = serde_json::from_value(payload["profile"].clone());
                // It says nothing of what was in there.
                let profile: Transferred = profile.map_err(|_| {
                    refused(
                        "import",
                        "The transferred ChatGPT connection is invalid or expired.",
                    )
                })?;
                let stop = self.stopping(&controller);
                let done = chatgpt.account.import(profile, &chatgpt.flow, stop).await;
                let changed = self.on_changed(&controller.instance.id, &controller.credentials);
                tokio::spawn(changed());
                done
            }
        }
    }

    /// Ends every sign-in that runs, and what it started. Tokens that are being
    /// renewed are saved first.
    pub async fn close(&self) {
        let Controllers { live, closing } = std::mem::take(&mut *self.locked());
        futures_util::future::join_all(live.iter().map(|one| one.flow.close())).await;
        futures_util::future::join_all(closing.iter().map(|(_, ended)| ended.cancelled())).await;
        let broker = std::mem::replace(&mut *self.broker.lock().await, Listening::Over);
        if let Listening::Open(broker) = broker {
            broker.close().await;
        }
        let accounts = self.accounts.lock();
        let accounts = accounts.unwrap_or_else(PoisonError::into_inner).clone();
        futures_util::future::join_all(accounts.values().map(|account| account.close())).await;
    }
}

#[async_trait]
impl Logins for SignIns {
    async fn account(&self, id: &ProviderInstanceId) -> Option<managed_codex::Account> {
        let credentials = self.chatgpt_account(id).read().await.ok()??;
        Some(managed_codex::Account {
            key: credentials.key(),
            shares: credentials.shares(),
            client_id: credentials.client_id,
            email: credentials
                .email
                .map(|email| email.trim().to_owned())
                .filter(|email| !email.is_empty()),
        })
    }

    async fn login(&self, id: &ProviderInstanceId) -> Result<(Login, SignInPass), String> {
        // Not in the middle of a sign-in or out.
        let pass = self.admit(id).map_err(|error| error.to_string())?;
        let login = self.codex_login(id).await.map_err(|error| error.detail)?;
        Ok((login, pass))
    }

    async fn catalog(&self, id: &ProviderInstanceId, key: &str) -> Option<Value> {
        self.chatgpt_account(id).catalog(key).await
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

    fn credentials(&self, id: &ProviderInstanceId) -> Option<talia_kernel::Credentials> {
        let controllers = self.up_to_date();
        let own = controllers.live.iter().find(|own| &own.instance.id == id)?;
        let (owner, key) = own.credentials();
        Some(talia_kernel::Credentials {
            kept_here: owner == Owner::T3,
            key,
        })
    }

    fn prompt_command<'a>(
        &'a self,
        id: &'a ProviderInstanceId,
        text: &'a str,
        sent_by_person: bool,
    ) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            if js::trim(text) != "/logout" || !self.has_typed_sign_out(id) {
                return Ok(false);
            }
            if !sent_by_person {
                return Err(ONLY_A_PERSON.to_owned());
            }
            let Some(this) = self.this.upgrade() else {
                return Ok(false);
            };
            // On its own: a turn that is stopped does not stop a change halfway.
            let done = tokio::spawn(this.log_out_as_typed(id.clone())).await;
            done.map_err(|_| "The sign-out ended unexpectedly.".to_owned())?
                .map_err(|error| error.detail)
        })
    }
}

fn no_transfer(operation: &'static str) -> Refused {
    let detail = "This provider does not support ChatGPT profile transfer.";
    refused(operation, detail)
}

/// One call about an instance's sign-in.
struct Call {
    /// What an error says was tried.
    name: &'static str,
    instance: ProviderInstanceId,
    /// Of whom: the client session.
    client: String,
    /// May hold a code or a password.
    payload: Value,
}

/// Of `ProviderAuthResponse` what some sign-in here asks for.
fn given(response: &Value) -> Option<Given> {
    if response["type"] == "browser" {
        return Some(Given::Consent(response["action"] == "accept"));
    }
    if response["type"] == "terminal" {
        let cells = |name: &str| u16::try_from(response["size"][name].as_u64()?).ok();
        return Some(Given::Terminal {
            data: response["data"].as_str()?.to_owned(),
            binary: response["binary"] == true,
            size: cells("cols").zip(cells("rows")),
        });
    }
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

/// Answers `server.logoutAcpRegistry`.
pub async fn log_out_acp(source: Source, request: RpcRequest) -> Result<Value, RpcError> {
    let instance = instance_of(&request.payload)?;
    let client = request.session.session_id.clone();
    // On its own: a client that leaves does not stop a change halfway.
    let done = tokio::spawn((source.0)().log_out_acp(instance, client)).await;
    done.map_err(|_| RpcError::Die("The sign-out ended unexpectedly.".to_owned()))?
        .map_err(|refusal| RpcError::Fail(refusal.wire()))
}

/// The service, once every feature has registered.
#[derive(Clone)]
pub struct Source(pub Arc<dyn Fn() -> Arc<SignIns> + Send + Sync>);

/// The one-shot methods, each with what [`Call::name`] is for it.
pub const CALLS: [(&str, &str); 8] = [
    ("provider.auth.start", "start"),
    ("provider.auth.respond", "respond"),
    ("provider.auth.complete", "complete"),
    ("provider.auth.cancel", "cancel"),
    ("provider.auth.removeMethod", "removeMethod"),
    ("provider.auth.logout", "logout"),
    ("provider.chatgpt.reconnect-profile", "export"),
    ("provider.chatgpt.import-profile", "import"),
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

/// `provider.consumeResetCredit`.
pub async fn consume_reset_credit(source: Source, request: RpcRequest) -> Result<Value, RpcError> {
    // A hub that shares accounts, which is for who reads the sources to redeem.
    if request.payload.get("sourceId").is_some() {
        return Err(RpcError::Fail(json!({
            "_tag": "UsageLimitSourceError",
            "detail": "The usage limit source is missing or disabled.",
        })));
    }
    let instance = instance_of(&request.payload)?;
    let shown = json!(instance);
    // On its own: it costs credit, and somebody has to hear what came of it.
    let work = async move { (source.0)().consume_reset_credit(&instance).await };
    let done = tokio::spawn(work).await;
    done.map_err(|_| RpcError::Die("The reset ended unexpectedly.".to_owned()))?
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
            Ok(controller) => Ok(Ok(controller)),
            Err(error) => match sign_ins.is_built_without(&instance) {
                Some(lacks) => Ok(Err(lacks)),
                None => Err(failure(&json!(instance), error)),
            },
        };
        let mut controller = find()?;
        loop {
            let mut states = match &controller {
                Ok(controller) => Some(controller.flow.subscribe(client).await),
                Err(lacks) => {
                    // Upstream has a sign-in here. The empty list tells the app
                    // that there is none on this server.
                    let (phase, message, owner) = match lacks {
                        Lacks::Driver => ("idle", None, Owner::Provider),
                        // The form for a new account shows what failed.
                        Lacks::Runtime => ("failed", Some(NOT_YET), Owner::T3),
                    };
                    let nothing = json!({
                        "instanceId": instance, "phase": phase, "flowId": null,
                        "authorizationUrl": null, "expiresAt": null, "message": message,
                        "methods": [], "interaction": null, "credentialOwner": owner,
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
                            (Ok(before), Ok(next)) => Arc::ptr_eq(before, next),
                            (Err(before), Err(next)) => before == next,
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

/// `provider.chatgpt.handoff.subscribe`: signs in for another server, whose
/// machine has no browser, and hands the login to the client. Nothing of it
/// stays here: upstream's `CodexChatGptHandoff.ts`.
pub struct HandOff(pub Source);

#[async_trait]
impl Streaming for HandOff {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let sign_ins = (self.0.0)();
        let instance = instance_of(&request.payload)?;
        let shown = json!(instance);
        let failed = |error| failure(&shown, error);
        let text = |key: &str| request.payload[key].as_str().unwrap_or_default().to_owned();
        let profile: Option<Registration> =
            serde_json::from_value(request.payload["profile"].clone())
                .map_err(|_| failed(refused("start", "This ChatGPT profile is invalid.")))?;
        let parts = sign_ins.parts(
            Arc::new(Memory::default()),
            text("environmentId"),
            text("returnUrl"),
        );
        let account = Account::new(instance.as_str(), parts);
        let hint = profile.as_ref().and_then(|it| it.id_token_hint.clone());
        if let Some(profile) = profile {
            account.remember(profile).await.map_err(failed)?;
        }
        let sign_in = ChatGptSignIn {
            account: Arc::clone(&account),
            hint,
            on_changed: Arc::new(|| Box::pin(async {})),
        };
        let env = sign_ins.deps.env.clone();
        let flow = Flow::new(instance.clone(), Owner::T3, Arc::new(sign_in), env);
        // Gives the attempt up when the client leaves.
        let flow = Closing(flow);
        let client = &request.session.session_id;
        let callback = Callback {
            mode: Some(CallbackMode::Server),
            return_url: Some(text("returnUrl")),
        };
        let method = Some("chatgpt".to_owned());
        let started = flow
            .0
            .start(client, method, callback, Box::pin(async { Ok(()) }));
        started.await.map_err(failed)?;
        let mut states = flow.0.subscribe(client).await;
        loop {
            let state = tokio::select! {
                state = states.recv() => state,
                () = request.cancelled.cancelled() => None,
            };
            let Some(state) = state else { return Ok(()) };
            if state["phase"] == "succeeded" {
                let profile = account.export().await.map_err(failed)?;
                let finished = json!({"phase": "finished", "profile": profile});
                return Ok(sink.send(vec![finished]).await?);
            }
            let is_over = state["phase"] == "failed" || state["phase"] == "cancelled";
            sink.send(vec![json!({"phase": "auth", "state": state})])
                .await?;
            if is_over {
                return Ok(());
            }
        }
    }
}

struct Closing(Flow);

impl Drop for Closing {
    fn drop(&mut self) {
        // It is told to stop at once; what is left ends on its own.
        drop(self.0.close());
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
    pub acp: Want<Accounts>,
    pub secrets: Want<dyn SecretReader>,
    pub runtimes: Want<Runtimes>,
    pub programs: Want<dyn Programs>,
    /// With `--dev-url` the app is on the development server.
    pub dev: Want<DevWeb>,
    /// See [`ChatGpt::program`].
    pub program: PathBuf,
}

impl Needs {
    pub fn deps(&self) -> Deps {
        let settings = self.settings.clone();
        let options = self.options.get();
        let env = self.env.get();
        let environment_id = talia_auth::environment_id(&options.state_dir, &*env.uuids);
        let host = Host::current(options.state_dir.clone());
        let test = host.env.get(OsStr::new("TALIA_CHATGPT_SIGN_IN"));
        let chatgpt = ChatGpt {
            is_used: self.programs.get().is_some(),
            place: chatgpt::Place::named(test.and_then(|it| it.to_str())),
            random: Arc::new(SystemRandom),
            environment_id: environment_id.unwrap_or_else(|error| {
                tracing::warn!(%error, "no sign-in with ChatGPT");
                String::new()
            }),
            program: self.program.clone(),
            origin: self
                .dev
                .get()
                .and_then(|dev| dev.origin.clone())
                .unwrap_or_else(|| talia_auth::local_origin(options.host.as_deref(), options.port)),
        };
        Deps {
            env: (**env).clone(),
            host,
            chatgpt,
            settings: Arc::new(move || match settings.get() {
                Some(settings) => settings.current(),
                None => Arc::new(config::default_settings()),
            }),
            reads: Arc::clone(self.reads.get()),
            sessions: Arc::clone(self.sessions.get()),
            snapshots: self.snapshots.get().cloned(),
            catalogs: self.catalogs.get().cloned().unwrap_or_default(),
            acp: self.acp.get().cloned(),
            secrets: self.secrets.get().cloned(),
            runtime: self.runtimes.get().map(|runtimes| {
                let directory = managed::directory(&self.options.get().base_dir);
                (directory, Arc::clone(runtimes))
            }),
        }
    }
}
