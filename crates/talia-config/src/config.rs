//! The config object and its stream.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt as _;
use futures_util::stream::{self, StreamExt as _};
use serde_json::{Map, Value, json};
use talia_app::{
    ACCOUNT_ONLY, ClientSession, ConfigCompactor, ConfigParts, Environment, HomeDoor, HookError,
    Need, Route, RpcError, RpcRequest, RpcSink, ServedAddress, ServerOptions, Streaming, Want,
};
use talia_contracts::{ServerConfig, ServerSettings};
use talia_kernel::Env;
use talia_prims::clock::timeout;
use tokio::sync::{OnceCell, watch};

use crate::discovery::{Discovery, direct};
use crate::{Host, die, now};

const SERVED_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) struct Config {
    pub options: Need<ServerOptions>,
    pub env: Need<Env>,
    pub environment: Need<dyn Environment>,
    pub parts: Need<ConfigParts>,
    pub host: Host,
    /// Whether `host` is still to be read.
    pub read_host: bool,
    pub found: OnceCell<Host>,
    pub discovery: Discovery,
    pub served: Want<dyn ServedAddress>,
    pub home: Want<dyn HomeDoor>,
}

/// The settings of a server nobody has configured, as upstream has them after
/// its first start (`serverSettings.ts:1155-1170` adds these two).
pub fn default_settings() -> Result<Value, serde_json::Error> {
    let settings: ServerSettings = serde_json::from_value(json!({
        "idleCompaction": "onReturn",
        "providerDisplayNamesMigrated": true,
    }))?;
    serde_json::to_value(settings)
}

/// Through the contract's type, which checks the values and fixes their order,
/// and keeps talia's own capabilities.
pub(crate) fn encode(config: Map<String, Value>) -> Result<Value, HookError> {
    let capabilities = config.get("environment").map(|it| &it["capabilities"]);
    let own: Vec<(&str, Value)> = { talia_contracts::ADDED_CAPABILITIES.iter() }
        .filter_map(|name| Some((*name, capabilities?.get(name)?.clone())))
        .collect();
    let marked = marked_addresses(config.get(ENDPOINTS));
    let config = Value::Object(config);
    let mut config = with_installation(config, "/environment/capabilities", |config| {
        serde_json::to_value(serde_json::from_value::<ServerConfig>(config)?)
    })?;
    for (name, value) in own {
        config["environment"]["capabilities"][name] = value;
    }
    let told = config.get_mut(ENDPOINTS).and_then(Value::as_array_mut);
    for one in told.into_iter().flatten() {
        if { marked.iter() }.any(|marked| one["httpBaseUrl"] == *marked) {
            one[ACCOUNT_ONLY] = Value::Bool(true);
        }
    }
    Ok(config)
}

const ENDPOINTS: &str = "directEndpoints";

/// Those at which only the devices of the account get in, which the contract's type does not know.
fn marked_addresses(endpoints: Option<&Value>) -> Vec<Value> {
    let told = endpoints.and_then(Value::as_array).into_iter().flatten();
    told.filter(|one| one[ACCOUNT_ONLY] == true)
        .map(|one| one["httpBaseUrl"].clone())
        .collect()
}

/// What `typed` makes of the value. How talia was installed is said at
/// `capabilities` in a kind of its own, which the contract's type reads as
/// absent: it is put back, as the descriptor has it.
pub(crate) fn with_installation(
    value: Value,
    capabilities: &str,
    typed: impl FnOnce(Value) -> serde_json::Result<Value>,
) -> Result<Value, HookError> {
    const INSTALLATION: &str = "serverInstallation";
    let said = value.pointer(capabilities);
    let said = said.and_then(|all| all.get(INSTALLATION)).cloned();
    let mut value = typed(value)?;
    if let (Some(said), Some(Value::Object(all))) = (said, value.pointer_mut(capabilities)) {
        all.entry(INSTALLATION).or_insert(said);
    }
    Ok(value)
}

/// `PROVIDER_SEND_TURN_MAX_DIRECT_FILE_BYTES`
const MAX_DIRECT_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// A direct route takes larger files than the descriptor says for everyone
/// (`directFileAttachments`, `ws.ts`).
fn for_route(environment: &mut Value, route: Route) {
    if route == Route::Relayed {
        return;
    }
    let files = environment
        .get_mut("capabilities")
        .and_then(|capabilities| capabilities.get_mut("fileAttachments"));
    if let Some(files) = files {
        *files = json!({ "maxUploadBytes": MAX_DIRECT_FILE_BYTES });
        if route == Route::TailscalePeer {
            files["tailscalePeer"] = Value::Bool(true);
        }
    }
}

impl Config {
    async fn host(&self) -> &Host {
        if !self.read_host {
            return &self.host;
        }
        self.found
            .get_or_init(|| async {
                tokio::task::spawn_blocking(Host::read)
                    .await
                    .unwrap_or_default()
            })
            .await
    }

    /// The first part's reason to answer with no config at all.
    pub(crate) fn readable(&self, session: &ClientSession, input: &Value) -> Result<(), RpcError> {
        let mut parts = self.parts.get().0.iter();
        match parts.find_map(|part| part.refusal(session, input)) {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        }
    }

    /// The port that is open at home for the devices of the account, for such a device: nobody else
    /// gets in there.
    fn home(&self, session: &ClientSession) -> Option<watch::Receiver<Vec<Value>>> {
        let home = self.home.get().filter(|_| session.is_of_account())?;
        Some(home.endpoints())
    }

    /// The addresses of the listener, and the one it is published under.
    async fn direct_endpoints(
        &self,
        session: &ClientSession,
        served: Option<String>,
    ) -> Vec<Value> {
        let options = self.options.get();
        let clock = &self.env.get().clock;
        let mut endpoints = self
            .discovery
            .endpoints(clock.as_ref(), options.host.clone(), options.port)
            .await;
        if let Some(url) = served {
            direct::drop_shadowed(&mut endpoints, &url, options.port);
            endpoints.push(json!({ "kind": "tailnet", "httpBaseUrl": url }));
        }
        if let Some(home) = self.home(session) {
            endpoints.extend(home.borrow().iter().cloned());
        }
        endpoints
    }

    /// Every field, the parts' own replacing the empty ones. A stream does not
    /// wait for the SSH targets (`deferred`): they follow.
    pub(crate) async fn current(
        &self,
        session: &ClientSession,
        input: &Value,
        deferred: bool,
    ) -> Result<Map<String, Value>, HookError> {
        let options = self.options.get();
        let state = &options.state_dir;
        let host = self.host().await;
        let clock = &self.env.get().clock;
        let targets = async {
            if deferred {
                self.discovery.known_targets(clock).unwrap_or_default()
            } else {
                self.discovery.targets(clock).await
            }
        };
        let served = async {
            let served = self.served.get()?;
            if deferred {
                return served.current();
            }
            // `TAILSCALE_ENDPOINT_TIMEOUT`: a start still under way is not
            // waited for longer than upstream's look takes.
            let mut changes = served.changes();
            match timeout(clock.as_ref(), SERVED_TIMEOUT, changes.next()).await {
                Some(first) => first.flatten(),
                None => served.current(),
            }
        };
        let endpoints = async { self.direct_endpoints(session, served.await).await };
        let (targets, endpoints) = tokio::join!(targets, endpoints);
        let mut config = Map::new();
        let mut set = |key: &str, value: Value| {
            config.insert(key.to_owned(), value);
        };
        let mut environment = self.environment.get().descriptor().await?;
        for_route(&mut environment, session.route());
        set("environment", environment);
        // Sign-in replaces this with what it enforces.
        set(
            "auth",
            json!({
                "policy": "loopback-browser",
                "bootstrapMethods": ["one-time-token"],
                "sessionMethods": [
                    "browser-session-cookie", "bearer-access-token", "dpop-access-token"
                ],
                "sessionCookieName": "t3_session",
                "serverUpdateScope": "environment:maintain",
            }),
        );
        set("cwd", json!(options.cwd.to_string_lossy()));
        if let Some(hostname) = &host.hostname {
            set("hostname", json!(hostname));
        }
        if let Some(home) = &host.home_directory {
            set("homeDirectory", json!(home));
        }
        set(
            "keybindingsConfigPath",
            json!(state.join("keybindings.json").to_string_lossy()),
        );
        for empty in ["keybindings", "issues", "providers", "availableEditors"] {
            set(empty, json!([]));
        }
        set("remoteOpenTargets", Value::Array(targets));
        set(ENDPOINTS, Value::Array(endpoints));
        set(
            "observability",
            json!({
                "logsDirectoryPath": state.join("logs").to_string_lossy(),
                "localTracingEnabled": false,
                // talia-web's traces route takes gzip.
                "browserTraceUpload": { "gzip": true, "sampleRoutineSpans": true },
                "otlpTracesEnabled": false,
                "otlpMetricsEnabled": false,
                "otlpLogsEnabled": false,
                "relayTracingAllowed": false,
            }),
        );
        set("settings", default_settings()?);
        set("serverTime", json!(now(&self.env)));
        for part in &self.parts.get().0 {
            config.extend(part.current(session, input));
        }
        Ok(config)
    }
}

/// Returns when the port at home was opened or shut somewhere. Never without one.
async fn moved(home: &mut Option<watch::Receiver<Vec<Value>>>) {
    if let Some(open) = home
        && open.changed().await.is_ok()
    {
        return;
    }
    *home = None;
    std::future::pending().await
}

/// What the stream waited for.
enum Next {
    /// A part's event; none when the parts have no more.
    Part(Option<Value>),
    /// A list of the config as it was found just now.
    Found(&'static str, Vec<Value>),
}

/// The config as one message, compacted where the client asked.
fn snapshot(
    current: &Map<String, Value>,
    compactors: &mut [Box<dyn ConfigCompactor>],
) -> Result<Value, RpcError> {
    let mut config = encode(current.clone()).map_err(die)?;
    let mut kind = "snapshot";
    if let Some(config) = config.as_object_mut() {
        for compactor in compactors {
            if compactor.snapshot(config) {
                kind = "compactSnapshot";
            }
        }
    }
    Ok(json!({ "version": 1, "type": kind, "config": config }))
}

pub(crate) struct ConfigStream(pub Arc<Config>);

#[async_trait]
impl Streaming for ConfigStream {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let config = &self.0;
        // Subscribed before reading, so a change in between is not lost.
        let mut events = stream::select_all(
            config
                .parts
                .get()
                .0
                .iter()
                .map(|part| part.events(&request.session, &request.payload)),
        );
        let mut home = config.home(&request.session);
        config.readable(&request.session, &request.payload)?;
        let mut current = config
            .current(&request.session, &request.payload, true)
            .await
            .map_err(die)?;
        let mut compactors: Vec<_> = config
            .parts
            .get()
            .0
            .iter()
            .filter_map(|part| part.compactor(&request.session, &request.payload))
            .collect();
        sink.send(vec![snapshot(&current, &mut compactors)?])
            .await?;

        let clock = config.env.get().clock.clone();
        let mut served = config
            .served
            .get()
            .map_or_else(|| stream::empty().boxed(), |served| served.changes())
            .fuse();
        let mut at = config.served.get().and_then(|served| served.current());
        // The targets the snapshot lacks or has from before.
        let mut late = config.discovery.settled_targets(&clock).boxed().fuse();
        let deltas = request.payload["discoveryDeltas"] == true;
        let mut events_over = false;

        loop {
            let next = tokio::select! {
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
                event = events.next(), if !events_over => Next::Part(event),
                targets = &mut late => Next::Found("remoteOpenTargets", targets),
                Some(address) = served.next() => {
                    at = address;
                    let endpoints = config.direct_endpoints(&request.session, at.clone()).await;
                    Next::Found(ENDPOINTS, endpoints)
                }
                () = moved(&mut home) => {
                    let endpoints = config.direct_endpoints(&request.session, at.clone()).await;
                    Next::Found(ENDPOINTS, endpoints)
                }
            };
            let event = match next {
                Next::Part(event) => event,
                Next::Found(key, found) => {
                    let found = Value::Array(found);
                    if current[key] == found {
                        continue;
                    }
                    current.insert(key.to_owned(), found.clone());
                    if !deltas {
                        sink.send(vec![snapshot(&current, &mut compactors)?])
                            .await?;
                        continue;
                    }
                    Some(json!({
                        "version": 1,
                        "type": "discoveryUpdated",
                        "payload": { key: found },
                    }))
                }
            };
            let Some(event) = event else {
                events_over = true;
                continue;
            };
            let kind = event["type"].as_str().unwrap_or_default();
            let merges = matches!(
                kind,
                "keybindingsUpdated" | "providerStatuses" | "settingsUpdated" | "discoveryUpdated"
            );
            if merges && let Some(payload) = event["payload"].as_object() {
                current.extend(payload.clone());
            }
            // Clients read the label from snapshots, so a rename sends one.
            if kind == "settingsUpdated" {
                let mut environment = config.environment.get().descriptor().await.map_err(die)?;
                for_route(&mut environment, request.session.route());
                if environment["label"] != current["environment"]["label"] {
                    current.insert("environment".to_owned(), environment);
                    sink.send(vec![snapshot(&current, &mut compactors)?])
                        .await?;
                    continue;
                }
            }
            let event = compactors
                .iter_mut()
                .fold(event, |event, compactor| compactor.event(event));
            sink.send(vec![event]).await?;
        }
    }
}
