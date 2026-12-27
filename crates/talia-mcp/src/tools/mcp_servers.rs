//! `t3_mcp_servers_read` and `t3_mcp_server_update`: the MCP servers this
//! environment gives agents (`toolkits/environment/handlers.ts`). A secret is
//! never shown; a new one comes from `request_secret` as a ref.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_agent_names::{DIRECT_SERVER, SERVER, STORED_DIRECT_SERVER, STORED_SERVER};
use talia_app::{Registry, Want};
use talia_contracts::{McpServerConfig, McpServerTransport, ProjectId, ServerSettings};
use talia_kernel::{SecretRefs, SettingsWriter};
use talia_prims::js;

use super::access::{Calling, Services, unavailable};
use super::output;
use super::routed::{Check, FULL_ACCESS, add_routed};
use crate::sign_ins::{McpSignIns, ServerChange};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

const READ: &str = "t3_mcp_servers_read";
const UPDATE: &str = "t3_mcp_server_update";
const NAME_LIMIT: usize = 48;
/// The names of this server's own MCP servers, as agents have them and as they
/// had them before.
const RESERVED: [&str; 4] = [SERVER, DIRECT_SERVER, STORED_SERVER, STORED_DIRECT_SERVER];

struct McpServers {
    services: Arc<Services>,
    writer: Want<dyn SettingsWriter>,
    secrets: Want<dyn SecretRefs>,
    sign_ins: Want<dyn McpSignIns>,
    update: bool,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    for (name, update, check) in [(READ, false, Check::Reads), (UPDATE, true, Check::Settings)] {
        let tool = McpServers {
            services: Arc::clone(services),
            writer: app.wants(),
            secrets: app.wants(),
            sign_ins: app.wants(),
            update,
        };
        add_routed(app, services, name, check, tool);
    }
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::orchestrator("invalid_request", message)
}

/// Arguments that fit the advertised schema and that upstream's decoder still
/// turns down.
fn refused(what: &str) -> ToolError {
    ToolError::InvalidArguments(what.to_owned())
}

/// A value of a variable, a header or a client secret.
enum Given {
    Plain(String),
    Ref { reference: String, prefix: String },
    Stored,
}

fn given(value: &Value) -> Result<Given, ToolError> {
    const WANTED: &str = "Expected a string, { secretRef, prefix? } or { stored: true }";
    if let Some(text) = value.as_str() {
        return Ok(Given::Plain(text.to_owned()));
    }
    if let Some(reference) = value["secretRef"].as_str() {
        let prefix = match value.get("prefix") {
            None => "",
            Some(prefix) => prefix.as_str().ok_or_else(|| refused(WANTED))?,
        };
        return Ok(Given::Ref {
            reference: reference.to_owned(),
            prefix: prefix.to_owned(),
        });
    }
    if value["stored"] == true {
        return Ok(Given::Stored);
    }
    Err(refused(WANTED))
}

/// What the agent asks the server to be.
#[derive(Default)]
struct Asked {
    enabled: Option<bool>,
    command: Option<String>,
    args: Option<Vec<Value>>,
    env: Option<Vec<(String, Given)>>,
    url: Option<String>,
    headers: Option<Vec<(String, Given)>>,
    /// A client the user registered, with its secret.
    oauth: Option<(String, Option<Given>)>,
}

fn trimmed(value: &Value) -> Option<String> {
    value.as_str().map(|text| js::trim(text).to_owned())
}

fn variables(value: &Value) -> Result<Option<Vec<(String, Given)>>, ToolError> {
    let Some(entries) = value.as_object() else {
        return Ok(None);
    };
    let entries = entries.iter().map(|(name, value)| {
        let name = js::trim(name);
        if name.is_empty() {
            return Err(refused("Expected a non-blank name"));
        }
        Ok((name.to_owned(), given(value)?))
    });
    entries.collect::<Result<Vec<_>, _>>().map(Some)
}

fn asked(server: &Value) -> Result<Asked, ToolError> {
    let oauth = match server.get("oauth") {
        None | Some(Value::Null) => None,
        Some(oauth) => {
            let client = trimmed(&oauth["clientId"]).ok_or_else(|| refused("Expected clientId"))?;
            let secret = match oauth.get("clientSecret") {
                None | Some(Value::Null) => None,
                Some(secret) => Some(given(secret)?),
            };
            Some((client, secret))
        }
    };
    Ok(Asked {
        enabled: server["enabled"].as_bool(),
        command: trimmed(&server["command"]),
        args: server["args"].as_array().cloned(),
        env: variables(&server["env"])?,
        url: trimmed(&server["url"]),
        headers: variables(&server["headers"])?,
        oauth,
    })
}

/// `McpServerName`
fn server_name(value: &str) -> Result<&str, ToolError> {
    let name = js::trim(value);
    let mut letters = name.chars();
    let starts = letters.next().is_some_and(|it| it.is_ascii_lowercase());
    let rest =
        letters.all(|it| it.is_ascii_lowercase() || it.is_ascii_digit() || matches!(it, '_' | '-'));
    if !starts || !rest || name.len() > NAME_LIMIT {
        return Err(refused(
            "Expected a server name of up to 48 characters matching ^[a-z][a-z0-9_-]*$",
        ));
    }
    if RESERVED.contains(&name) {
        return Err(refused(&format!("\"{name}\" is reserved for T3 Code.")));
    }
    Ok(name)
}

/// The names whose secret is stored for the transport that is asked for.
fn stored(existing: Option<&Value>, command: bool) -> Vec<&str> {
    let Some(transport) = existing.map(|entry| &entry["transport"]) else {
        return Vec::new();
    };
    // Keys are stored per transport (env or header), so one survives only on
    // the same transport.
    let kind = if command { "stdio" } else { "http" };
    if transport["type"] != kind {
        return Vec::new();
    }
    let list = if command { "env" } else { "headers" };
    let variables = transport[list].as_array().into_iter().flatten();
    variables
        .filter(|variable| held(variable))
        .filter_map(|variable| variable["name"].as_str())
        .collect()
}

/// Whether a sensitive value is stored.
fn held(variable: &Value) -> bool {
    variable["sensitive"] == true && variable["value"].as_str().is_some_and(|it| !it.is_empty())
}

/// `mcpServersView`: a secret only as `{ stored }`.
fn view(servers: &Value) -> Value {
    fn shown(variable: &Value) -> Value {
        if variable["sensitive"] == true {
            json!({ "stored": held(variable) })
        } else {
            variable["value"].clone()
        }
    }
    let values = |list: &Value| -> Value {
        let variables = list.as_array().into_iter().flatten();
        let entries = variables.filter_map(|variable| {
            let name = variable["name"].as_str()?;
            Some((name.to_owned(), shown(variable)))
        });
        Value::Object(entries.collect::<Map<_, _>>())
    };
    let servers = servers
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, entry)| {
            let enabled = entry["enabled"].clone();
            let transport = &entry["transport"];
            let shown = match transport["type"].as_str() {
                Some("stdio") => json!({
                    "enabled": enabled,
                    "command": transport["command"],
                    "args": transport["args"],
                    "env": values(&transport["env"]),
                }),
                Some(_) => {
                    let mut shown = json!({
                        "enabled": enabled,
                        "url": transport["url"],
                        "headers": values(&transport["headers"]),
                    });
                    if let Some(client) = transport["oauth"].as_object() {
                        let mut oauth = json!({ "clientId": client.get("clientId") });
                        if let Some(secret) = client.get("clientSecret").filter(|it| !it.is_null())
                        {
                            oauth["clientSecret"] = shown_secret(secret);
                        }
                        shown["oauth"] = oauth;
                    }
                    shown
                }
                None => json!({ "enabled": enabled }),
            };
            (name.clone(), shown)
        });
    json!({ "servers": Value::Object(servers.collect()) })
}

fn shown_secret(secret: &Value) -> Value {
    if secret["sensitive"] == true {
        json!({ "stored": held(secret) })
    } else {
        secret["value"].clone()
    }
}

/// The servers of the environment, or a project's own.
fn servers<'a>(settings: &'a Value, project: Option<&str>) -> &'a Value {
    match project {
        None => &settings["mcpServers"],
        Some(project) => &settings["projectSettingsOverrides"][project]["mcpServers"],
    }
}

fn entry<'a>(settings: &'a Value, project: Option<&str>, name: &str) -> Option<&'a Value> {
    servers(settings, project).get(name)
}

fn value_of(settings: &ServerSettings) -> Result<Value, ToolError> {
    serde_json::to_value(settings).map_err(unavailable)
}

fn transport(config: Option<&Value>) -> Result<Option<McpServerTransport>, ToolError> {
    let config = config.map(|config| serde_json::from_value::<McpServerConfig>(config.clone()));
    let config = config.transpose().map_err(unavailable)?;
    Ok(config.map(|config| config.transport))
}

impl McpServers {
    fn settings(&self) -> Result<Arc<ServerSettings>, ToolError> {
        let settings = self.services.settings.get();
        let settings = settings.ok_or_else(|| unavailable("no settings"))?;
        Ok(settings.current())
    }

    async fn require_project(&self, id: &str) -> Result<(), ToolError> {
        let listed = match self.services.projects.get() {
            Some(projects) => projects.list().await.map_err(unavailable)?,
            None => Vec::new(),
        };
        if listed.iter().any(|project| project.id.as_str() == id) {
            return Ok(());
        }
        Err(invalid("The project was not found."))
    }

    async fn read(&self, project: Option<&str>) -> Result<Value, ToolError> {
        let settings = value_of(&*self.settings()?)?;
        if let Some(project) = project {
            self.require_project(project).await?;
        }
        Ok(view(servers(&settings, project)))
    }

    /// The value behind a ref, which only the project it was asked in gets.
    async fn taken(
        &self,
        reference: &str,
        project: Option<&ProjectId>,
    ) -> Result<String, ToolError> {
        let project = project.ok_or_else(|| {
            invalid("A `secretRef` can only be used from the thread that asked for it.")
        })?;
        let secrets = self.secrets.get();
        let secrets = secrets.ok_or_else(|| unavailable("no secrets"))?;
        let secret = secrets.consume_secret(reference, project).await;
        secret
            .map(|secret| secret.reveal().to_owned())
            .map_err(invalid)
    }

    /// `mcpServerConfig`. `project` is the one of the calling thread.
    async fn config(
        &self,
        asked: &Asked,
        existing: Option<&Value>,
        project: Option<&ProjectId>,
    ) -> Result<Value, ToolError> {
        let command = asked.command.is_some();
        if command == asked.url.is_some() {
            return Err(invalid("Give either `command` or `url`."));
        }
        if command && asked.headers.is_some() {
            return Err(invalid("`headers` go with `url`."));
        }
        if !command && (asked.args.is_some() || asked.env.is_some()) {
            return Err(invalid("`args` and `env` go with `command`."));
        }
        if command && asked.oauth.is_some() {
            return Err(invalid("`oauth` goes with `url`."));
        }
        let entries = if command { &asked.env } else { &asked.headers };
        let entries = entries.as_deref().unwrap_or_default();
        let kept = stored(existing, command);
        const REF: &str = "A `secretRef` can only be used from the thread that asked for it.";
        // Checked before any secretRef is used: each one is good for a single
        // save.
        for (name, value) in entries {
            match value {
                Given::Stored if !kept.contains(&name.as_str()) => {
                    return Err(invalid(format!("No secret is stored for {name}.")));
                }
                Given::Ref { .. } if project.is_none() => return Err(invalid(REF)),
                _ => {}
            }
        }
        let client_secret = asked.oauth.as_ref().and_then(|(_, secret)| secret.as_ref());
        let has_client_secret = existing
            .map(|entry| &entry["transport"])
            .filter(|transport| transport["type"] == "http")
            .is_some_and(|transport| held(&transport["oauth"]["clientSecret"]));
        match client_secret {
            Some(Given::Stored) if !has_client_secret => {
                return Err(invalid("No OAuth client secret is stored for this server."));
            }
            Some(Given::Ref { .. }) if project.is_none() => return Err(invalid(REF)),
            _ => {}
        }
        let mut variables = Vec::with_capacity(entries.len());
        for (name, value) in entries {
            variables.push(match value {
                Given::Plain(value) => {
                    json!({ "name": name, "value": value, "sensitive": false })
                }
                Given::Stored => json!({
                    "name": name, "value": "", "sensitive": true, "valueRedacted": true,
                }),
                Given::Ref { reference, prefix } => {
                    let value = prefix.clone() + &self.taken(reference, project).await?;
                    json!({ "name": name, "value": value, "sensitive": true })
                }
            });
        }
        let secret = match client_secret {
            None => None,
            Some(Given::Plain(value)) => Some(json!({ "value": value, "sensitive": false })),
            Some(Given::Stored) => {
                Some(json!({ "value": "", "sensitive": true, "valueRedacted": true }))
            }
            Some(Given::Ref { reference, prefix }) => {
                let value = prefix.clone() + &self.taken(reference, project).await?;
                Some(json!({ "value": value, "sensitive": true }))
            }
        };
        let enabled = asked.enabled.unwrap_or(true);
        let transport = if command {
            let args = asked.args.clone().unwrap_or_default();
            json!({ "type": "stdio", "command": asked.command, "args": args, "env": variables })
        } else {
            let mut transport = json!({ "type": "http", "url": asked.url, "headers": variables });
            if let Some((client, _)) = &asked.oauth {
                let mut oauth = json!({ "clientId": client });
                if let Some(secret) = secret {
                    oauth["clientSecret"] = secret;
                }
                transport["oauth"] = oauth;
            }
            transport
        };
        Ok(json!({ "enabled": enabled, "transport": transport }))
    }

    /// `projectServerEntry`: a project's own server, or with only `enabled`, a
    /// switch on the environment's.
    async fn project_entry(
        &self,
        asked: &Asked,
        existing: Option<&Value>,
        inherited: Option<&Value>,
        project: Option<&ProjectId>,
    ) -> Result<Value, ToolError> {
        if asked.command.is_some() || asked.url.is_some() {
            return self.config(asked, existing, project).await;
        }
        if asked.args.is_some() || asked.env.is_some() || asked.headers.is_some() {
            return Err(invalid(
                "Give `command` or `url`, or only `enabled` to switch the environment's.",
            ));
        }
        if inherited.is_none() {
            return Err(invalid(
                "The environment has no server by that name to switch.",
            ));
        }
        Ok(json!({ "enabled": asked.enabled.unwrap_or(true) }))
    }

    /// The caller as it is when the change is made: its turn may have ended,
    /// or its modes changed, since the call came in.
    async fn still_allowed(&self, call: &ToolCall) -> Result<Calling, ToolError> {
        let calling = self.services.acting_caller(&call.caller).await?;
        calling.full_access(FULL_ACCESS, "change projects or environment settings")?;
        Ok(calling)
    }

    async fn update(&self, call: &ToolCall) -> Result<Value, ToolError> {
        let arguments = &call.arguments;
        let name = arguments.get("name").and_then(Value::as_str);
        let name = server_name(name.unwrap_or_default())?;
        let server = match arguments.get("server") {
            None | Some(Value::Null) => None,
            Some(server) => Some(asked(server)?),
        };
        let project = arguments.get("projectId").and_then(Value::as_str);
        let project = project.map(js::trim);
        let writer = self.writer.get();
        let writer = writer.ok_or_else(|| unavailable("no settings"))?;

        // The check and the save are one for the thread: a second call of its
        // agent sees what the first saved, and its modes cannot change between
        // the two.
        let thread = call.caller.thread_id().cloned();
        // A server without an engine has no commands to hold off.
        let held = match (&thread, self.services.dispatcher.get()) {
            (Some(thread), Some(dispatcher)) => Some(dispatcher.lock_thread(thread).await),
            _ => None,
        };
        let calling = self.still_allowed(call).await?;
        let caller_project = calling.own("projectId");
        let caller_project = caller_project.and_then(|id| ProjectId::new(id).ok());
        let settings = self.settings()?;
        let current = value_of(&settings)?;

        if let Some(project) = project {
            self.require_project(project).await?;
            let entry = match &server {
                None => None,
                Some(server) => Some(
                    self.project_entry(
                        server,
                        entry(&current, Some(project), name),
                        entry(&current, None, name),
                        caller_project.as_ref(),
                    )
                    .await?,
                ),
            };
            let saved = writer.update_project_mcp_server(project, name, entry).await;
            let saved = value_of(&*saved.map_err(unavailable)?)?;
            return Ok(view(servers(&saved, Some(project))));
        }

        let existing = entry(&current, None, name);
        let config = match &server {
            None => None,
            Some(server) => Some(
                self.config(server, existing, caller_project.as_ref())
                    .await?,
            ),
        };
        let previous = transport(existing)?;
        let next = transport(config.as_ref())?;
        let sign_ins = self.sign_ins.get().cloned();
        let owned = name.to_owned();
        let failed = |detail: String| ToolError::orchestrator("orchestration_error", detail);
        if let Some(sign_ins) = &sign_ins {
            let change = ServerChange {
                settings: &settings,
                name,
                previous: previous.as_ref(),
                next: next.as_ref(),
                thread: thread.as_ref(),
            };
            sign_ins
                .before_server_saved(&change)
                .await
                .map_err(failed)?;
        }
        // Once the save is made, its cleanup runs, also when the agent gives
        // up on the call: a grant of the old address would outlive the server.
        let writer = Arc::clone(writer);
        let patch = json!({ "mcpServers": { (owned.as_str()): config } });
        let saving = tokio::spawn(async move {
            let saved = writer.update(patch).await.map_err(unavailable)?;
            let change = ServerChange {
                settings: &settings,
                name: &owned,
                previous: previous.as_ref(),
                next: next.as_ref(),
                thread: thread.as_ref(),
            };
            if let Some(sign_ins) = &sign_ins {
                sign_ins.server_saved(&change).await.map_err(failed)?;
            }
            // Telling the thread takes the lock itself.
            drop(held);
            if let Some(sign_ins) = &sign_ins {
                sign_ins.announce_saved(&change).await;
            }
            Ok::<_, ToolError>(saved)
        });
        let saved = saving.await.map_err(unavailable)??;
        Ok(view(servers(&value_of(&saved)?, None)))
    }
}

#[async_trait]
impl Tool for McpServers {
    fn is_available(&self) -> bool {
        if self.update {
            self.writer.get().is_some()
        } else {
            self.services.settings.get().is_some()
        }
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        if self.update {
            let answer = self.update(&call).await?;
            return Ok(output(UPDATE, &answer));
        }
        self.services.caller(&call.caller).await?;
        let project = call.arguments.get("projectId").and_then(Value::as_str);
        let answer = self.read(project.map(js::trim)).await?;
        Ok(output(READ, &answer))
    }
}
