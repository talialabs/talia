use std::path::PathBuf;
use std::sync::Arc;

use futures_util::stream::BoxStream;
use serde_json::{Map, Value};

use crate::rpc::ClientSession;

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
    /// Later events (`{ version, type, payload }`). Called before `current`, so
    /// a change between the two is sent rather than lost.
    fn events(&self, _session: &ClientSession, _input: &Value) -> BoxStream<'static, Value> {
        Box::pin(futures_util::stream::empty())
    }
}

/// Filled with `app.slot::<ConfigParts>().0.push(..)`.
#[derive(Clone, Default)]
pub struct ConfigParts(pub Vec<Arc<dyn ConfigPart>>);
