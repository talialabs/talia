//! The app's questions about `cloudflared`: whether there is one, and to
//! install it (`cloud.getRelayClientStatus`, `cloud.installRelayClient`).

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, Registry, RpcError, RpcRequest, RpcSink, ServerOptions, Streaming, Unary};
use talia_kernel::Env;
use tokio::sync::mpsc;

use crate::relay_client::{RelayClient, Status, VERSION, Variables, platform};

/// `RelayClientStatus`
fn status(status: Status) -> Value {
    match status {
        Status::Available(found) => json!({
            "status": "available",
            "executablePath": found.path,
            "source": found.source,
            "version": found.version,
        }),
        Status::Missing => json!({ "status": "missing", "version": VERSION }),
        Status::Unsupported => {
            let (platform, arch) = platform();
            json!({
                "status": "unsupported", "platform": platform, "arch": arch, "version": VERSION,
            })
        }
    }
}

struct Program {
    options: Need<ServerOptions>,
    env: Need<Env>,
    variables: Variables,
    client: OnceLock<RelayClient>,
}

impl Program {
    fn client(&self) -> &RelayClient {
        self.client.get_or_init(|| {
            let clock = Arc::clone(&self.env.get().clock);
            let variables = Arc::clone(&self.variables);
            RelayClient::new(&self.options.get().base_dir, variables, clock)
        })
    }
}

struct Resolve(Arc<Program>);
struct Install(Arc<Program>);

#[async_trait]
impl Unary for Resolve {
    async fn call(&self, _: RpcRequest) -> Result<Value, RpcError> {
        Ok(status(self.0.client().resolve().await))
    }
}

#[async_trait]
impl Streaming for Install {
    async fn run(&self, _: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let (stages, mut reached) = mpsc::unbounded_channel();
        let install = async move {
            let report = |stage| {
                let _ = stages.send(stage);
            };
            self.0.client().install(&report).await
        };
        let tell = async {
            while let Some(stage) = reached.recv().await {
                let stage = json!({ "type": "progress", "stage": stage.name() });
                sink.send(vec![stage]).await?;
            }
            Ok::<_, RpcError>(())
        };
        // Whoever leaves ends the installation, as upstream.
        let install = async { Ok(install.await) };
        let (installed, ()) = tokio::try_join!(install, tell)?;
        let found = installed.map_err(|error| {
            tracing::warn!(
                cause = error.cause.as_deref(),
                "no relay client was installed: {error}"
            );
            RpcError::Fail(json!({
                "_tag": "RelayClientInstallFailedError",
                "reason": error.reason,
                "message": error.message,
            }))
        })?;
        let complete = json!({ "type": "complete", "status": status(Status::Available(found)) });
        Ok(sink.send(vec![complete]).await?)
    }
}

pub(crate) fn register(app: &mut Registry, variables: Variables) {
    let program = Arc::new(Program {
        options: app.needs(),
        env: app.needs(),
        variables,
        client: OnceLock::new(),
    });
    app.unary("cloud.getRelayClientStatus", Resolve(Arc::clone(&program)));
    app.stream("cloud.installRelayClient", Install(program));
}
