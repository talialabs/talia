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

/// What the lifecycle `welcome` event says besides the folder:
/// `bootstrapProjectId` and the like (`serverRuntimeStartup.ts:302-386`).
/// Provided by whoever makes the first project.
#[async_trait]
pub trait WelcomeTargets: Send + Sync {
    async fn targets(&self) -> Map<String, Value>;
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
