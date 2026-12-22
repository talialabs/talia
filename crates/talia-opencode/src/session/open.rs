//! Reaching the server of a session and telling it what it needs
//! (`openSession` of `adapter.ts`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts::{McpServerTransport, McpServerVariable};
use talia_model::*;
use talia_provider::failure::UserFacing;
use talia_provider::{AdapterError, MCP_SERVER, McpSession, OpenAdapterSession, OpenSession};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use super::{Shared, State, events, record, turns};
use crate::adapter::{Instance, capabilities};
use crate::client::Client;
use crate::owner::Owner;
use crate::server::{self, Launch, Owned};

/// How long the server's events are waited for before the session is used.
const SUBSCRIBE: Duration = Duration::from_secs(10);

/// The server of a session: the configured one, or one of its own.
pub(super) enum Server {
    External,
    Owned { server: Owned, launch: Box<Launch> },
}

impl Server {
    /// Ends the process of a server talia started.
    pub async fn close(&self) {
        if let Self::Owned { server, launch } = self {
            server.close(launch.as_ref()).await;
        }
    }
}

fn failed(
    instance: &Instance,
    input: &OpenSession,
    cause: impl std::error::Error + Send + Sync + 'static,
) -> AdapterError {
    AdapterError::OpenSession {
        driver: instance.driver.clone(),
        session: input.provider_session_id.clone(),
        requires_sign_in: false,
        cause: Some(Arc::new(cause)),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Refused(String);

/// Starts or reaches a server and checks its version.
async fn connect(
    instance: &Arc<Instance>,
    input: &OpenSession,
    cwd: &str,
) -> Result<(Server, Client, String), AdapterError> {
    let refuse = |detail: String| failed(instance, input, Refused(detail));
    let clock = &*instance.host.env.clock;
    let configured = talia_prims::js::trim(&instance.settings.server_url);
    let mut env = instance.env.clone();
    for (name, value) in &input.runtime_policy.environment {
        env.insert(name.into(), value.reveal().into());
    }
    let (server, client, version) = if configured.is_empty() {
        let owner: &Owner = &instance.owner;
        let launch = Launch {
            env: env.clone(),
            ..owner.launch.clone()
        };
        let server = launch.start(cwd).await.map_err(&refuse)?;
        let client = Client::new(
            instance.http.clone(),
            &server.serving.url,
            &server.password,
            cwd,
        );
        let version = server.version.clone();
        let launch = Box::new(launch);
        (Server::Owned { server, launch }, client, version)
    } else {
        let password = &instance.settings.server_password;
        let client = Client::new(instance.http.clone(), configured, password, cwd);
        let version = server::verify(&client, &env, clock)
            .await
            .map_err(&refuse)?;
        (Server::External, client, version)
    };
    let broken = if crate::version::is_second_generation(&version) {
        Some("OpenCode 2 is not supported by this server yet. Use OpenCode 1.x.".to_owned())
    } else {
        crate::version::refusal(Some(&version))
    };
    if let Some(broken) = broken {
        server.close().await;
        return Err(failed(instance, input, UserFacing(broken)));
    }
    Ok((server, client, version))
}

fn variables(list: &[McpServerVariable]) -> Value {
    Value::Object(
        list.iter()
            .map(|it| (it.name.as_str().to_owned(), json!(it.value)))
            .collect(),
    )
}

/// Tells the server of talia's own tools and of the user's MCP servers.
async fn add_tools(client: &Client, session: &McpSession, external: bool) -> Result<(), String> {
    // A server talia did not start shares what is added with all its clients.
    if external {
        return Ok(());
    }
    let own = json!({
        "name": MCP_SERVER,
        "config": {
            "type": "remote",
            "url": session.endpoint,
            "headers": {"Authorization": session.authorization.reveal()},
            "oauth": false,
        },
    });
    client
        .post("/mcp", Some(&own))
        .await
        // Not the answer: it may quote the token.
        .map_err(|error| {
            let status = error
                .status
                .map_or_else(|| "none".to_owned(), |it| it.to_string());
            format!("OpenCode did not take the server's own tools (HTTP status {status}).")
        })?;
    // Eight at a time, as upstream adds them. One that fails must not stop the
    // session.
    let mut adding = tokio::task::JoinSet::new();
    for server in &session.tools.servers {
        let config = match &server.transport {
            McpServerTransport::McpStdioTransport(stdio) => {
                let mut command = vec![stdio.command.as_str().to_owned()];
                command.extend(stdio.args.iter().cloned());
                json!({
                    "type": "local",
                    "command": command,
                    "environment": variables(&stdio.env),
                })
            }
            McpServerTransport::McpHttpTransport(http) => json!({
                "type": "remote",
                "url": http.url,
                "headers": variables(&http.headers),
            }),
        };
        while adding.len() >= 8 {
            adding.join_next().await;
        }
        let name = server.name.as_str().to_owned();
        let body = json!({"name": name, "config": config});
        let client = client.clone();
        adding.spawn(async move {
            match client.post("/mcp", Some(&body)).await {
                Ok(statuses) => {
                    let status = statuses[&name]["status"].as_str();
                    if status.is_some_and(|status| status != "connected") {
                        tracing::warn!(server = %name, "OpenCode did not connect an MCP server");
                    }
                }
                // Not the answer: it may quote the server's variables and
                // headers.
                Err(error) => {
                    tracing::warn!(server = %name, status = error.status, "could not add an MCP server to OpenCode");
                }
            }
        });
    }
    while adding.join_next().await.is_some() {}
    Ok(())
}

pub(crate) async fn open(
    instance: Arc<Instance>,
    input: OpenSession,
) -> Result<OpenAdapterSession, AdapterError> {
    let cwd = match &input.runtime_policy.cwd {
        Some(cwd) => cwd.clone(),
        None => instance.host.cwd.display().to_string(),
    };
    let (server, client, _version) = connect(&instance, &input, &cwd).await?;
    let external = matches!(server, Server::External);
    let mcp = instance.host.mcp.read(&input.thread_id);
    let own_tools = mcp.is_some() && !external;
    let orchestration = mcp.as_deref().filter(|_| own_tools).map(|session| {
        let has = |capability| session.capabilities.contains(&capability);
        crate::prompt::orchestration(
            has(talia_provider::McpCapability::Device),
            has(talia_provider::McpCapability::Preview),
            &session.missing_tools,
        )
    });
    if let Some(session) = &mcp
        && let Err(detail) = add_tools(&client, session, external).await
    {
        server.close().await;
        return Err(failed(&instance, &input, Refused(detail)));
    }
    let now = instance.host.env.now();
    let session: ProviderSession = record(
        &instance.driver,
        json!({
            "id": input.provider_session_id,
            "driver": instance.driver,
            "providerInstanceId": instance.id,
            "status": "ready",
            "cwd": cwd,
            "model": input.model_selection.model,
            "capabilities": capabilities(),
            "createdAt": now,
            "updatedAt": now,
            "lastError": null,
        }),
    )?;
    let (out, mut waiting) = mpsc::unbounded_channel();
    // Upstream's queue has no limit; the forwarder gives the consumer its
    // bounded stream without making the reader wait.
    let (sender, receiver) = mpsc::channel(256);
    tokio::spawn(async move {
        while let Some(event) = waiting.recv().await {
            if sender.send(event).await.is_err() {
                break;
            }
        }
    });
    let state = State {
        out: Some(out),
        session: session.clone(),
        threads: Default::default(),
        requests: Default::default(),
        answered: Default::default(),
        lost: None,
        closing: false,
        connected: false,
        catalog: Default::default(),
        receipts: Default::default(),
        children: Default::default(),
        named: Default::default(),
        text_due: None,
        message_clock: (-1, 0),
    };
    let shared = Arc::new(Shared {
        thread_id: input.thread_id.clone(),
        session_id: input.provider_session_id.clone(),
        opened: session,
        cwd,
        client,
        external,
        server: Mutex::new(Some(server)),
        state: std::sync::Mutex::new(state),
        orchestration,
        own_tools,
        changed: Notify::new(),
        ended: CancellationToken::new(),
        instance: Arc::clone(&instance),
    });
    // Nothing is missed of what happens after this.
    let subscribed =
        talia_prims::timeout(&*instance.host.env.clock, SUBSCRIBE, events::start(&shared));
    match subscribed.await {
        Some(Ok(())) => {}
        other => {
            let detail = match other {
                Some(Err(error)) => error.message,
                _ => "OpenCode did not open its event stream.".to_owned(),
            };
            turns::close(&shared).await;
            return Err(failed(&instance, &input, Refused(detail)));
        }
    }
    Ok(OpenAdapterSession {
        runtime: Arc::new(turns::Session::new(shared)),
        events: receiver,
    })
}
