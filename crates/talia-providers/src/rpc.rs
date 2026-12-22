//! `server.refreshProviders` and the `providers` part of the server config.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use talia_app::{ClientSession, ConfigPart, RpcError, RpcRequest, Unary};

use crate::config::CLAUDE;
use crate::registry::Providers;
use crate::usage;

pub const REFRESH: &str = "server.refreshProviders";
/// Asked by a client that fetches what is there in a folder when it needs it.
const ON_DEMAND: &str = "workspaceSnapshotsOnDemand";
/// Upstream waits for the list to be quiet this long before it sends it.
const DEBOUNCE: Duration = Duration::from_millis(200);

/// The providers, built when first asked for.
pub type Source = Arc<dyn Fn() -> Arc<Providers> + Send + Sync>;

pub struct Refresh(pub Source);

#[async_trait]
impl Unary for Refresh {
    async fn call(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let payload = &request.payload;
        let flag = |key: &str| payload[key] == true;
        // talia downloads no model catalog.
        if flag("modelCatalogOnly") {
            return Ok(json!({"providers": []}));
        }
        let providers_now = (self.0)();
        let instance = payload["instanceId"].as_str();
        if flag("limitsOnly") {
            tokio::select! {
                () = providers_now.refresh_limits(instance) => {}
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
            }
            return Ok(json!({"providers": []}));
        }
        let folder = instance.zip(payload["cwd"].as_str());
        let refresh = async {
            match folder {
                Some((instance, cwd)) => {
                    let fresh = flag("fresh");
                    providers_now.refresh_folder(instance, cwd, fresh).await
                }
                None => providers_now.refresh(instance).await,
            }
        };
        let mut providers = tokio::select! {
            providers = refresh => providers,
            () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
        };
        if flag("omitProviders") && folder.is_none() {
            return Ok(json!({"providers": []}));
        }
        if flag(ON_DEMAND) {
            if flag("usageLimitsCommand") {
                usage::add_command(&mut providers);
            }
            match folder {
                None => without_folders(&mut providers),
                Some((instance, cwd)) => {
                    let catalog = flag("providerCatalogsOnDemand");
                    let names = catalog && flag("machineCatalog");
                    providers.retain(|provider| provider["instanceId"] == instance);
                    for provider in &mut providers {
                        only_folder(provider, cwd, catalog, names);
                    }
                }
            }
        }
        Ok(json!({"providers": providers}))
    }
}

fn without_folders(providers: &mut [Value]) {
    for provider in providers {
        if let Some(provider) = provider.as_object_mut() {
            provider.shift_remove("workspaceSnapshots");
        }
    }
}

/// Leaves of an instance what the caller reads of the answer for a folder; the
/// config stream carries the rest. `catalog` is for one that has no machine
/// catalog to fall back on, `names` for one that wants its names too.
fn only_folder(provider: &mut Value, cwd: &str, catalog: bool, names: bool) {
    let scans = provider["driver"] == CLAUDE;
    let mut folders = match provider["workspaceSnapshots"].take() {
        Value::Array(folders) => folders,
        _ => Vec::new(),
    };
    folders.retain(|folder| folder["cwd"] == cwd);
    if folders.is_empty() && catalog && scans {
        folders.push(json!({
            "cwd": cwd,
            "checkedAt": provider["checkedAt"],
            "slashCommands": provider["slashCommands"],
            "slashCommandsPending": true,
            "skills": provider["skills"],
        }));
    }
    let (mut commands, mut skills) = (json!([]), json!([]));
    if names && scans {
        let machine = json!([provider["slashCommands"], provider["skills"]]);
        let digest = Sha256::digest(talia_json::stringify(&machine).as_bytes());
        let digest: String = digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        provider["catalogDigest"] = digest.into();
        let named = |command: &Value| json!({"name": command["name"]});
        let all = provider["slashCommands"].as_array().into_iter().flatten();
        commands = all.map(named).collect();
        skills = provider["skills"].take();
        for skill in skills.as_array_mut().into_iter().flatten() {
            if let Some(skill) = skill.as_object_mut() {
                skill.shift_remove("description");
                skill.shift_remove("shortDescription");
            }
        }
    }
    provider["models"] = json!([]);
    provider["slashCommands"] = commands;
    provider["skills"] = skills;
    provider["workspaceSnapshots"] = folders.into();
}

/// The list as a subscriber with these options is told it.
fn listed(mut providers: Vec<Value>, input: &Value) -> Vec<Value> {
    if input[ON_DEMAND] == true {
        without_folders(&mut providers);
    }
    if input["usageLimitsCommand"] == true {
        usage::add_command(&mut providers);
    }
    providers
}

pub struct Config(pub Source);

impl ConfigPart for Config {
    fn current(&self, _session: &ClientSession, input: &Value) -> Map<String, Value> {
        let mut part = Map::new();
        let providers = listed((self.0)().current(), input);
        part.insert("providers".to_owned(), providers.into());
        part
    }

    /// `providerStatuses`, when the list differs from what was last sent. The
    /// stream never ends.
    fn events(&self, _session: &ClientSession, input: &Value) -> BoxStream<'static, Value> {
        let input = input.clone();
        let providers = (self.0)();
        let changes = providers.changes();
        let sent = listed(providers.current(), &input);
        stream::unfold(
            (providers, changes, sent, input),
            |(providers, mut changes, mut sent, input)| async move {
                loop {
                    changes.changed().await.ok()?;
                    while let Ok(Ok(())) = tokio::time::timeout(DEBOUNCE, changes.changed()).await {
                    }
                    // Folders alone are no news to a client that fetches them.
                    let next = listed(providers.current(), &input);
                    if next == sent {
                        continue;
                    }
                    sent.clone_from(&next);
                    let event = json!({
                        "version": 1,
                        "type": "providerStatuses",
                        "payload": {"providers": next},
                    });
                    return Some((event, (providers, changes, sent, input)));
                }
            },
        )
        .boxed()
    }
}
