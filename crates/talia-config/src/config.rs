//! The config object and its stream.

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::FutureExt as _;
use futures_util::stream::{self, StreamExt as _};
use serde_json::{Map, Value, json};
use talia_app::{
    ClientSession, ConfigCompactor, ConfigParts, Environment, HookError, Need, Route, RpcError,
    RpcRequest, RpcSink, ServerOptions, Streaming,
};
use talia_contracts::{ServerConfig, ServerSettings};
use talia_kernel::Env;
use tokio::sync::OnceCell;

use crate::discovery::Discovery;
use crate::{Host, die, now};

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

/// Through the contract's type, which checks the values and fixes their order.
pub(crate) fn encode(config: Map<String, Value>) -> Result<Value, HookError> {
    let config: ServerConfig = serde_json::from_value(Value::Object(config))?;
    Ok(serde_json::to_value(config)?)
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
        let (targets, endpoints) = tokio::join!(
            targets,
            self.discovery
                .endpoints(clock.as_ref(), options.host.clone(), options.port),
        );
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
        set("directEndpoints", Value::Array(endpoints));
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
        // The targets the snapshot lacks or has from before.
        let mut late = config.discovery.settled_targets(&clock).boxed().fuse();
        let deltas = request.payload["discoveryDeltas"] == true;
        let mut events_over = false;

        loop {
            let event = tokio::select! {
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
                event = events.next(), if !events_over => event,
                targets = &mut late => {
                    let targets = Value::Array(targets);
                    if current["remoteOpenTargets"] == targets {
                        continue;
                    }
                    current.insert("remoteOpenTargets".to_owned(), targets.clone());
                    if deltas {
                        Some(json!({
                            "version": 1,
                            "type": "discoveryUpdated",
                            "payload": { "remoteOpenTargets": targets },
                        }))
                    } else {
                        sink.send(vec![snapshot(&current, &mut compactors)?])
                            .await?;
                        continue;
                    }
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
