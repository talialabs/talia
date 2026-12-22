//! The calls about the registry (`ws.ts`).

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{Registry as App, RpcError, RpcRequest};
use talia_claude_cli::process_env;
use talia_contracts_rpc::{
    AcpRegistryAcceptUrlAuthInput, AcpRegistryManagedBinaryUninstallInput, AcpRegistryPrepareInput,
    AcpRegistrySearchInput,
};
use talia_kernel::{Env, SettingsReader};

use crate::agents::{Agents, Shared};
use crate::refusal::Refusal;

fn read<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
    serde_json::from_value(payload)
        .map_err(|_| RpcError::Die("The request could not be read.".to_owned()))
}

fn refused(refusal: Refusal) -> RpcError {
    RpcError::Fail(refusal.wire())
}

/// The server's agents, which only a test is without.
fn agents(shared: &Shared) -> Result<&Agents, RpcError> {
    shared
        .agents()
        .ok_or_else(|| RpcError::Die("This server has no ACP Registry.".to_owned()))
}

/// Whether an instance of the settings still is the registry agent `id`.
fn referenced(settings: &dyn SettingsReader, id: &str) -> bool {
    let settings = settings.current();
    settings.provider_instances.values().any(|instance| {
        let Some(config) = instance.config.as_ref().and_then(Value::as_object) else {
            return false;
        };
        let text = |key: &str| config.get(key).and_then(Value::as_str);
        instance.driver == "acpRegistry"
            && text("source") != Some("local")
            && text("agentId").is_some_and(|agent| talia_prims::js::trim(agent) == id)
    })
}

pub fn register(app: &mut App, shared: &Arc<Shared>) {
    let env = app.needs::<Env>();
    let own = Arc::clone(shared);
    app.unary(
        "server.acceptAcpRegistryUrlAuth",
        move |request: RpcRequest| {
            let (own, env) = (Arc::clone(&own), env.clone());
            async move {
                let input: AcpRegistryAcceptUrlAuthInput = read(request.payload)?;
                let now = env.get().clock.now_millis();
                let id = input.elicitation_id.as_str();
                let accepted = own.accept_page(input.instance_id.as_str(), id, now);
                Ok(json!({"accepted": accepted}))
            }
        },
    );
    let settings = app.needs::<dyn SettingsReader>();
    let own = Arc::clone(shared);
    app.unary(
        "server.uninstallAcpRegistryManagedBinary",
        move |request: RpcRequest| {
            let (own, settings) = (Arc::clone(&own), settings.clone());
            async move {
                let input: AcpRegistryManagedBinaryUninstallInput = read(request.payload)?;
                let id = input.agent_id.as_str();
                let referenced = referenced(&**settings.get(), id);
                agents(&own)?
                    .uninstall(id, referenced)
                    .await
                    .map_err(refused)
            }
        },
    );
    let own = Arc::clone(shared);
    app.unary("server.searchAcpRegistry", move |request: RpcRequest| {
        let own = Arc::clone(&own);
        async move {
            let input: AcpRegistrySearchInput = read(request.payload)?;
            let limit = input.limit.flatten();
            let catalog = agents(&own)?.catalog();
            catalog
                .search(input.query.as_str(), limit, &process_env())
                .await
                .map_err(refused)
        }
    });
    let own = Arc::clone(shared);
    app.unary(
        "server.prepareAcpRegistryAgent",
        move |request: RpcRequest| {
            let own = Arc::clone(&own);
            async move {
                let input: AcpRegistryPrepareInput = read(request.payload)?;
                let agents = agents(&own)?;
                agents
                    .prepare(input.agent_id.as_str(), &process_env())
                    .await
                    .map_err(refused)
            }
        },
    );
}
