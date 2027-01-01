use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde_json::{Map, Value};
use tokio::sync::watch;

use crate::lifecycle::HookError;
use crate::rpc::{ClientSession, RpcError};

/// How this server was started (part of upstream's `ServerConfig`,
/// `config.ts`). A service `talia-server` provides.
#[derive(Clone, Debug)]
pub struct ServerOptions {
    pub host: Option<String>,
    pub port: u16,
    /// `~/.t3` upstream; another folder in every test.
    pub base_dir: PathBuf,
    /// `<base_dir>/userdata`: database, settings, secrets, attachments, logs.
    pub state_dir: PathBuf,
    pub cwd: PathBuf,
    /// The built web app. Without it only the API is served.
    pub static_dir: Option<PathBuf>,
    pub no_browser: bool,
    pub auto_bootstrap_project_from_cwd: bool,
}

/// A web app on a development server of its own (`--dev-url`, upstream's
/// `devUrl`), and the pages besides this server's that may send it their
/// cookie (`T3CODE_DEV_ALLOWED_ORIGINS`). `talia-server` provides it when
/// either is set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevWeb {
    /// The development server's address, as a URL writes itself.
    pub url: Option<String>,
    /// The origin of [`Self::url`].
    pub origin: Option<String>,
    pub allowed_origins: Vec<String>,
}

/// `--mode desktop`: a desktop app started this server, and its window gets in
/// with what the app sent along (`--bootstrap-fd`). `talia-server` provides it
/// in that mode.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Desktop {
    /// A credential the app made up. Unused when `secret` is there.
    pub token: Option<String>,
    /// The app derives a new credential from it every half day.
    pub secret: Option<String>,
    /// What the server proves to hold, so the app knows it from another
    /// listener at the same address.
    pub readiness_secret: Option<String>,
}

impl std::fmt::Debug for Desktop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let held = |secret: &Option<String>| secret.as_ref().map(|_| "[redacted]");
        f.debug_struct("Desktop")
            .field("token", &held(&self.token))
            .field("secret", &held(&self.secret))
            .field("readiness_secret", &held(&self.readiness_secret))
            .finish()
    }
}

/// The https address under which another part publishes this server
/// (`--tailscale-serve`): one more of the config's `directEndpoints`. Provided
/// by `talia-tailscale`.
pub trait ServedAddress: Send + Sync {
    /// `httpBaseUrl`, while it answers as this server.
    fn current(&self) -> Option<String>;
    /// The answer once the first look is over, then each new one.
    fn changes(&self) -> BoxStream<'static, Option<String>>;
}

/// Put on every request that came through the public tunnel, told apart by the
/// host name and the headers Cloudflare adds. A client can make its request look
/// like one of these, which only takes rights away from it; one that did come
/// through the tunnel cannot lose the mark. Whoever sent it is somewhere on the
/// internet, whatever its headers say.
#[derive(Clone, Copy, Debug)]
pub struct ViaTunnel;

/// Put on every request that came to the port that is open on the local network for the devices of
/// the Talia Connect account alone ([`HomeDoor`]). By which listener it came decides, nothing that
/// is in it. Sign-in then takes the session of such a device and no other.
#[derive(Clone, Copy, Debug)]
pub struct ViaHome;

/// Whether the devices of the account are to reach this server on its local network without the
/// tunnel. `talia-connect` provides it: a person says so, and it ends with the link.
pub trait HomeWish: Send + Sync {
    fn wanted(&self) -> watch::Receiver<bool>;
}

/// The port that is open for them. `talia-server` provides it.
pub trait HomeDoor: Send + Sync {
    /// Whether it can be opened at all: whoever says themselves where the server listens has decided.
    fn possible(&self) -> bool;
    /// Where it is open now, as `directEndpoints` of the config has them, each marked with
    /// [`ACCOUNT_ONLY`].
    fn endpoints(&self) -> watch::Receiver<Vec<Value>>;
}

/// The field of an address of the config at which only devices of the account get in: no pairing link
/// leads there, and no other server. Talia's own; upstream's apps pass over it.
pub const ACCOUNT_ONLY: &str = "accountOnly";

/// The host name this server has on the internet, always reached by HTTPS.
/// `talia-tunnel` provides it.
pub trait PublicHost: Send + Sync {
    /// The name the server was started with, reachable or not.
    fn configured(&self) -> Option<String>;
    /// The name while the tunnel is connected.
    fn serving(&self) -> Option<String>;
}

/// One feature's share of the `subscribeServerConfig` stream (`ws.ts:2247-2840`).
/// `talia-config` puts the shares of [`ConfigParts`] into one snapshot and
/// merges their events, so a feature adds a field without touching it.
///
/// `input` is the request's payload: some flags of the client change the form.
pub trait ConfigPart: Send + Sync {
    /// Keys of the `ServerConfig` object, for example `settings`.
    fn current(&self, session: &ClientSession, input: &Value) -> Map<String, Value>;
    /// Why the client gets no config at all: `server.getConfig` and
    /// `subscribeServerConfig` fail when a file behind it cannot be read.
    fn refusal(&self, _session: &ClientSession, _input: &Value) -> Option<RpcError> {
        None
    }
    /// Later events (`{ version, type, payload }`). Called before `current`, so
    /// a change between the two is sent rather than lost.
    fn events(&self, _session: &ClientSession, _input: &Value) -> BoxStream<'static, Value> {
        Box::pin(futures_util::stream::empty())
    }
    /// For a client that asked for a compact form (`ws.ts:798-923`): what this
    /// part changes in the messages of one stream just before they are sent.
    fn compactor(
        &self,
        _session: &ClientSession,
        _input: &Value,
    ) -> Option<Box<dyn ConfigCompactor>> {
        None
    }
}

/// See [`ConfigPart::compactor`].
pub trait ConfigCompactor: Send {
    /// Rewrites the `config` of a snapshot. True when it is no longer a
    /// `ServerConfig` and has to go out as a `compactSnapshot`.
    fn snapshot(&mut self, config: &mut Map<String, Value>) -> bool;
    /// Rewrites a later event.
    fn event(&mut self, event: Value) -> Value;
}

/// Fields that never change, such as what a feature can do.
pub struct FixedConfig(pub Map<String, Value>);

impl FixedConfig {
    /// Fields that are only there or not.
    pub fn flags(names: &[&str]) -> Self {
        let flags = names.iter().map(|name| ((*name).to_owned(), true.into()));
        Self(flags.collect())
    }
}

impl ConfigPart for FixedConfig {
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        self.0.clone()
    }
}

/// Filled with `app.slot::<ConfigParts>().0.push(..)`.
#[derive(Clone, Default)]
pub struct ConfigParts(pub Vec<Arc<dyn ConfigPart>>);

/// Who this server is: `ExecutionEnvironmentDescriptor`, the answer of
/// `/.well-known/t3/environment`, which the config and lifecycle streams
/// repeat. Provided by `talia-web`.
#[async_trait]
pub trait Environment: Send + Sync {
    /// The descriptor as it is now: renaming the environment changes it.
    async fn descriptor(&self) -> Result<Value, HookError>;
}

/// Whether this machine is usually on: the descriptor's `alwaysOn`. Provided by
/// `talia-connect`.
pub trait AlwaysOn: Send + Sync {
    /// `None` until that is known.
    fn always_on(&self) -> Option<bool>;
}

/// Why a request was refused or failed, in the extensions of its response. It is
/// never sent: a command that answers its own request says it.
#[derive(Clone, Debug)]
pub struct Reason(pub String);

/// The capabilities a feature advertises in the descriptor once it is built,
/// for example `commandOutputStreaming`:
/// `app.slot::<EnvironmentCapabilities>().0.insert(..)`.
#[derive(Clone, Debug, Default)]
pub struct EnvironmentCapabilities(pub Map<String, Value>);

impl EnvironmentCapabilities {
    /// Advertises capabilities that are only there or not.
    pub fn announce(&mut self, names: &[&str]) {
        let flags = names.iter().map(|name| ((*name).to_owned(), true.into()));
        self.0.extend(flags);
    }
}

/// How this server updates itself, for the descriptor and the lifecycle
/// `ready` event. Always `wants`: without it nothing is offered.
/// `talia-service`.
pub trait ServerUpdates: Send + Sync {
    /// While a checked newer version of talia waits.
    fn offer(&self) -> Option<UpdateOffer>;
    /// What the descriptor's `serverInstallation` says besides its kind, for
    /// talia's own apps: `release`, and either `updatesTo` or `cannotUpdate`.
    fn installation(&self) -> Map<String, Value> {
        Map::new()
    }
    /// `ServerSelfUpdateOutcome` of the last update, once it is over.
    fn outcome(&self) -> Option<Value>;
}

/// What the descriptor says while a newer version waits.
#[derive(Clone, Debug, PartialEq)]
pub struct UpdateOffer {
    /// In the place of `serverVersion`.
    pub server_version: String,
    pub capabilities: Map<String, Value>,
}

/// What the lifecycle `welcome` event says besides the folder:
/// `bootstrapProjectId` and the like (`serverRuntimeStartup.ts:302-386`).
/// Provided by whoever makes the first project.
#[async_trait]
pub trait WelcomeTargets: Send + Sync {
    async fn targets(&self) -> Map<String, Value>;
}

/// Which rescan reads the login shell's `PATH` again. Each keeps what it read
/// for a while of its own, as upstream's two caches do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rescan {
    Providers,
    SourceControl,
}

/// `refreshPathFromLoginShell`: what the login shell names now is searched by
/// every later lookup and by what is started afterwards. The server provides
/// it.
#[async_trait]
pub trait LoginPath: Send + Sync {
    async fn reread(&self, by: Rescan);
}

/// The usage limit sources of the settings (`usage/UsageLimitSources.ts`), for
/// the methods of other features. `talia-limit-sources` provides it.
#[async_trait]
pub trait LimitSources: Send + Sync {
    /// Reads every source again.
    async fn refresh(&self);

    /// The drivers the sources read limits of, and `*` once a hub that could
    /// not be read may route any of them.
    fn drivers(&self) -> watch::Receiver<BTreeSet<String>>;

    /// `provider.consumeResetCredit` with a `sourceId`.
    async fn consume_reset_credit(&self, payload: Value) -> Result<Value, RpcError>;
}
