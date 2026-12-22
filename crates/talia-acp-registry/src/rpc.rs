//! The calls about the registry (`ws.ts`).

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_app::{Registry as App, RpcError, RpcRequest};
use talia_claude_cli::process_env;
use talia_contracts_rpc::{AcpRegistryPrepareInput, AcpRegistrySearchInput};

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

pub fn register(app: &mut App, shared: &Arc<Shared>) {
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
