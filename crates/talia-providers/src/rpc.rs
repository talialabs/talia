//! `server.refreshProviders` and the `providers` part of the server config.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use talia_app::{ClientSession, ConfigPart, RpcError, RpcRequest, Unary, Want};
use talia_contracts::AuthEnvironmentScope;
use talia_kernel::CheckpointScopes;
use talia_provider::{McpSessions, StartupFailure};
use tokio::sync::watch;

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

pub struct Refresh {
    pub providers: Source,
    /// Told where a person is about to start a turn.
    pub checkpoints: Want<dyn CheckpointScopes>,
}

#[async_trait]
impl Unary for Refresh {
    async fn call(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let payload = &request.payload;
        let flag = |key: &str| payload[key] == true;
        let providers_now = (self.providers)();
        if flag("modelCatalogOnly") {
            tokio::select! {
                () = providers_now.refresh_model_catalog() => {}
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
            }
            return Ok(json!({"providers": []}));
        }
        let instance = payload["instanceId"].as_str();
        // A refresh of everything reads the usage limit sources again too.
        let sources = async {
            if instance.is_none()
                && let Some(sources) = providers_now.limit_sources()
            {
                sources.refresh().await;
            }
        };
        if flag("limitsOnly") {
            tokio::select! {
                _ = async { tokio::join!(sources, providers_now.refresh_limits(instance, flag("fresh"))) } => {}
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
            }
            return Ok(json!({"providers": []}));
        }
        let folder = instance.zip(payload["cwd"].as_str());
        let reload = flag("reloadSecrets") && folder.is_none();
        if reload {
            providers_now.forget_secrets(instance).await;
        }
        // A composer asks about its folder when it opens and while a person
        // types: the checkpoint of the turn to come is made ready then
        // (`ws.ts`, `server.refreshProviders`). A session that may only read
        // cannot start one, and nothing waits.
        if let Some((_, cwd)) = folder
            && flag(ON_DEMAND)
            && !flag("fresh")
            && request
                .session
                .has_scope(AuthEnvironmentScope::OrchestrationOperate.as_str())
            && let Some(checkpoints) = self.checkpoints.get().cloned()
        {
            let cwd = cwd.to_owned();
            tokio::spawn(async move { checkpoints.prepare_project_checkpoint(&cwd).await });
        }
        let refresh = async {
            // Awaited, as the hub's answer is what the caller is shown next.
            sources.await;
            if flag("refreshModels") {
                providers_now.reload_models().await;
            }
            let providers = match folder {
                Some((instance, cwd)) => {
                    let fresh = flag("fresh");
                    providers_now.refresh_folder(instance, cwd, fresh).await
                }
                None if reload => providers_now.refresh_reloaded(instance).await,
                None => providers_now.refresh(instance).await,
            };
            if flag("refreshModels") && providers_now.refresh_models(instance).await? {
                return Ok::<_, (String, String)>(providers_now.current());
            }
            Ok(providers)
        };
        let mut providers = tokio::select! {
            providers = refresh => providers.map_err(|(instance, why)| {
                RpcError::Fail(json!({
                    "_tag": "ProviderSetupError",
                    "instanceId": instance,
                    "operation": "refresh-models",
                    "detail": why,
                }))
            })?,
            () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
        };
        if flag("omitProviders") && folder.is_none() {
            return Ok(json!({"providers": []}));
        }
        if flag(ON_DEMAND) {
            if flag("usageLimitsCommand") {
                usage::add_command(&mut providers, &providers_now.source_drivers().borrow());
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

/// Adds to each instance the MCP servers its agents could not use
/// (`withMcpFailures`).
fn with_failures(providers: &mut [Value], failures: &[StartupFailure]) {
    for provider in providers {
        let own = failures
            .iter()
            .filter(|failure| provider["instanceId"] == failure.instance_id.as_str());
        let own: Vec<Value> = own
            .map(|StartupFailure { failure, .. }| {
                let mut shown = json!({
                    "name": failure.name,
                    "definedBy": failure.defined_by.as_str(),
                    "projectId": failure.project_id,
                    "canDisable": failure.can_disable,
                });
                if let Some(sign_in) = &failure.sign_in {
                    shown["signIn"] = json!(sign_in);
                }
                shown
            })
            .collect();
        if !own.is_empty() {
            provider["mcpStartupFailures"] = own.into();
        }
    }
}

/// The list as a subscriber with these options is told it.
fn listed(
    mut providers: Vec<Value>,
    failures: &[StartupFailure],
    drivers: &BTreeSet<String>,
    input: &Value,
) -> Vec<Value> {
    with_failures(&mut providers, failures);
    if input[ON_DEMAND] == true {
        without_folders(&mut providers);
    }
    if input["usageLimitsCommand"] == true {
        usage::add_command(&mut providers, drivers);
    }
    providers
}

/// What can change the list: the instances, the MCP servers that failed and
/// the drivers the usage limit sources read.
type News = (
    watch::Receiver<u64>,
    watch::Receiver<Vec<StartupFailure>>,
    watch::Receiver<BTreeSet<String>>,
);

/// Waits for the next change to the list. `None` when there will be none.
async fn changed((providers, failures, drivers): &mut News) -> Option<()> {
    let failure = async {
        // A client that may not see them has nobody who tells of any.
        if failures.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    let driver = async {
        // There may be no sources.
        if drivers.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        changed = providers.changed() => changed.ok(),
        () = failure => Some(()),
        () = driver => Some(()),
    }
}

pub struct Config(pub Source, pub Want<McpSessions>);

impl Config {
    /// Which MCP servers did not start, for a client that may do something
    /// about it. Others get a list that stays empty.
    fn failures(&self, session: &ClientSession) -> watch::Receiver<Vec<StartupFailure>> {
        let may_see = session.has_scope(AuthEnvironmentScope::ProvidersManage.as_str());
        let sessions = self.1.get().filter(|_| may_see);
        sessions.map_or_else(
            || watch::Sender::default().subscribe(),
            |sessions| sessions.startup_failures(),
        )
    }
}

impl ConfigPart for Config {
    fn current(&self, session: &ClientSession, input: &Value) -> Map<String, Value> {
        let mut part = Map::new();
        let shared = (self.0)();
        let providers = listed(
            shared.current(),
            &self.failures(session).borrow(),
            &shared.source_drivers().borrow(),
            input,
        );
        part.insert("providers".to_owned(), providers.into());
        part
    }

    /// `providerStatuses`, when the list differs from what was last sent. The
    /// stream never ends.
    fn events(&self, session: &ClientSession, input: &Value) -> BoxStream<'static, Value> {
        let input = input.clone();
        let providers = (self.0)();
        let changes = providers.changes();
        let mut failures = self.failures(session);
        let mut drivers = providers.source_drivers();
        let sent = listed(
            providers.current(),
            &failures.borrow_and_update(),
            &drivers.borrow_and_update(),
            &input,
        );
        stream::unfold(
            (providers, (changes, failures, drivers), sent, input),
            |(providers, mut news, mut sent, input)| async move {
                loop {
                    changed(&mut news).await?;
                    while let Ok(Some(())) =
                        tokio::time::timeout(DEBOUNCE, changed(&mut news)).await
                    {
                    }
                    // Folders alone are no news to a client that fetches them.
                    let next = listed(
                        providers.current(),
                        &news.1.borrow(),
                        &news.2.borrow(),
                        &input,
                    );
                    if next == sent {
                        continue;
                    }
                    sent.clone_from(&next);
                    let event = json!({
                        "version": 1,
                        "type": "providerStatuses",
                        "payload": {"providers": next},
                    });
                    return Some((event, (providers, news, sent, input)));
                }
            },
        )
        .boxed()
    }
}
