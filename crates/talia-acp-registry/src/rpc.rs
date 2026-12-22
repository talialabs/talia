//! The calls about the registry (`ws.ts`).

use std::sync::{Arc, OnceLock};

use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_app::{Need, Registry as App, RpcError, RpcRequest, ServerOptions};
use talia_claude_cli::process_env;
use talia_contracts_rpc::AcpRegistrySearchInput;
use talia_kernel::Env;

use crate::catalog::{Catalog, REGISTRY};
use crate::fetch::Https;
use crate::refusal::Refusal;

/// Stands in for the registry, for a test on this computer.
const OTHER_REGISTRY: &str = "TALIA_ACP_REGISTRY_URL";

/// The catalog, built on first use: the server's folders are known only once
/// every feature has registered.
pub struct Shared {
    env: Need<Env>,
    options: Need<ServerOptions>,
    catalog: OnceLock<Catalog>,
}

impl Shared {
    #[must_use]
    pub fn new(env: Need<Env>, options: Need<ServerOptions>) -> Self {
        Self {
            env,
            options,
            catalog: OnceLock::new(),
        }
    }

    pub fn catalog(&self) -> &Catalog {
        self.catalog.get_or_init(|| {
            let url = std::env::var(OTHER_REGISTRY).unwrap_or_else(|_| REGISTRY.to_owned());
            Catalog::new(
                url,
                &self.options.get().base_dir.join("caches"),
                Arc::new(Https::default()),
                Arc::clone(&self.env.get().clock),
            )
        })
    }
}

fn read<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
    serde_json::from_value(payload)
        .map_err(|_| RpcError::Die("The request could not be read.".to_owned()))
}

fn refused(refusal: Refusal) -> RpcError {
    RpcError::Fail(refusal.wire())
}

pub fn register(app: &mut App, shared: &Arc<Shared>) {
    let own = Arc::clone(shared);
    app.unary("server.searchAcpRegistry", move |request: RpcRequest| {
        let own = Arc::clone(&own);
        async move {
            let input: AcpRegistrySearchInput = read(request.payload)?;
            let limit = input.limit.flatten();
            own.catalog()
                .search(input.query.as_str(), limit, &process_env())
                .await
                .map_err(refused)
        }
    });
}
