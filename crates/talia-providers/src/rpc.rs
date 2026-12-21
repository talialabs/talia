//! `server.refreshProviders` and the `providers` part of the server config.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use serde_json::{Map, Value, json};
use talia_app::{ClientSession, ConfigPart, RpcError, RpcRequest, Unary};

use crate::registry::Providers;

pub const REFRESH: &str = "server.refreshProviders";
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
        // talia downloads no model catalog and reads no usage limits.
        if flag("modelCatalogOnly") || flag("limitsOnly") {
            return Ok(json!({"providers": []}));
        }
        let providers_now = (self.0)();
        let instance = payload["instanceId"].as_str();
        let folder = payload["cwd"].as_str().filter(|_| instance.is_some());
        // A refresh for one folder is for its skills and commands, which talia
        // does not list per folder: nothing is checked again.
        let mut providers = match folder {
            Some(_) => providers_now.current(),
            None => tokio::select! {
                providers = providers_now.refresh(instance) => providers,
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
            },
        };
        if flag("omitProviders") && folder.is_none() {
            return Ok(json!({"providers": []}));
        }
        if flag("workspaceSnapshotsOnDemand") {
            for provider in &mut providers {
                if let Some(provider) = provider.as_object_mut() {
                    provider.shift_remove("workspaceSnapshots");
                }
            }
            if folder.is_some() {
                providers.retain(|provider| provider["instanceId"].as_str() == instance);
                for provider in &mut providers {
                    // The caller reads only the folder's part; the config
                    // stream carries the rest.
                    for key in ["models", "slashCommands", "skills", "workspaceSnapshots"] {
                        provider[key] = json!([]);
                    }
                }
            }
        }
        Ok(json!({"providers": providers}))
    }
}

pub struct Config(pub Source);

impl ConfigPart for Config {
    fn current(&self, _session: &ClientSession, _input: &Value) -> Map<String, Value> {
        let mut part = Map::new();
        part.insert("providers".to_owned(), (self.0)().current().into());
        part
    }

    /// `providerStatuses`, when the list differs from what was last sent. The
    /// stream never ends.
    fn events(&self, _session: &ClientSession, _input: &Value) -> BoxStream<'static, Value> {
        let providers = (self.0)();
        let changes = providers.changes();
        let sent = providers.current();
        stream::unfold(
            (providers, changes, sent),
            |(providers, mut changes, mut sent)| async move {
                loop {
                    changes.changed().await.ok()?;
                    while let Ok(Ok(())) = tokio::time::timeout(DEBOUNCE, changes.changed()).await {
                    }
                    let next = providers.current();
                    if next == sent {
                        continue;
                    }
                    sent.clone_from(&next);
                    let event = json!({
                        "version": 1,
                        "type": "providerStatuses",
                        "payload": {"providers": next},
                    });
                    return Some((event, (providers, changes, sent)));
                }
            },
        )
        .boxed()
    }
}
