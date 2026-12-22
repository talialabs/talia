//! The server's own MCP server and the user's, as a CLI gets them:
//! `claudeMcpQueryOverrides` (`ClaudeAdapter.ts:2981-3118`).

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_claude_cli::{HandlerError, HookCallback, HookInput};
use talia_contracts::{McpHttpTransport, McpServerTransport, McpServerVariable};
use talia_provider::{MCP_SERVER, McpCapability, McpSession, McpTools, RuntimePolicy};
use tokio_util::sync::CancellationToken;

use crate::policy::is_read_only;

/// One tool of the server waits up to an hour for a person.
const TOOL_TIMEOUT_MS: u32 = 65 * 60 * 1_000;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Texts {
    general: String,
    browser: String,
    device: String,
    read_only_tools: Vec<String>,
}

static TEXTS: LazyLock<Texts> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/mcp-instructions.json"))
        .expect("the embedded texts are generated and tested")
});

/// What a CLI with an MCP session is started with.
#[derive(Clone, PartialEq)]
pub struct Mcp {
    /// Added to what the policy allows. The server's tools must not ask: some
    /// modes would refuse them, and in others nobody is there to answer. The
    /// user's servers are not in it.
    pub allowed_tools: Vec<String>,
    /// For `mcp_set_servers`. Never on the command line: it holds a token.
    pub servers: Vec<(String, Value)>,
    /// Switched off skills and servers, for `--settings`.
    pub settings: Option<Map<String, Value>>,
    browser: bool,
    device: bool,
}

impl Mcp {
    pub fn new(session: &McpSession, policy: &RuntimePolicy) -> Self {
        let own = json!({
            "type": "http",
            "url": session.endpoint,
            "headers": { "Authorization": session.authorization.reveal() },
            "timeout": TOOL_TIMEOUT_MS,
        });
        let users = session.tools.servers.iter();
        let mut servers: Vec<(String, Value)> = users
            .map(|server| (server.name.clone(), user_server(&server.transport)))
            .filter(|(name, _)| name != MCP_SERVER)
            .collect();
        servers.push((MCP_SERVER.to_owned(), own));
        Self {
            allowed_tools: if is_read_only(policy) {
                TEXTS.read_only_tools.clone()
            } else {
                vec![format!("mcp__{MCP_SERVER}__*")]
            },
            servers,
            settings: switches(&session.tools),
            browser: session.capabilities.contains(&McpCapability::Preview),
            device: session.capabilities.contains(&McpCapability::Device),
        }
    }

    /// What goes after the runtime instructions, in the same paragraph.
    pub fn instructions(&self) -> String {
        let mut text = TEXTS.general.clone();
        for part in self.for_subagents() {
            text.push_str(&format!("\n{part}\n"));
        }
        text
    }

    fn for_subagents(&self) -> impl Iterator<Item = &'static str> {
        let browser = self.browser.then_some(TEXTS.browser.as_str());
        let device = self.device.then_some(TEXTS.device.as_str());
        browser.into_iter().chain(device)
    }

    /// Claude's own subagents start from their task, not from the session's
    /// system prompt, so a hook tells them.
    pub fn subagent_hook(&self) -> Option<Arc<dyn HookCallback>> {
        let parts: Vec<_> = self.for_subagents().collect();
        (!parts.is_empty()).then(|| Arc::new(SubagentStart(parts.join("\n\n"))) as _)
    }

    /// The launch arguments' settings with the switches on top
    /// (`withThreadSkillSettings`).
    pub fn over(&self, launch: Option<Map<String, Value>>) -> Option<Map<String, Value>> {
        let Some(switches) = &self.settings else {
            return launch;
        };
        let Some(mut settings) = launch else {
            return Some(switches.clone());
        };
        let mut skills = match settings.get("skillOverrides") {
            Some(Value::Object(skills)) => skills.clone(),
            _ => Map::new(),
        };
        if let Some(Value::Object(off)) = switches.get("skillOverrides") {
            skills.extend(off.clone());
        }
        let denied: Vec<Value> = [&settings, switches]
            .into_iter()
            .filter_map(|from| from.get("deniedMcpServers")?.as_array().cloned())
            .flatten()
            .collect();
        let any_denied =
            settings.contains_key("deniedMcpServers") || switches.contains_key("deniedMcpServers");
        settings.extend(switches.clone());
        settings.insert("skillOverrides".into(), Value::Object(skills));
        if any_denied {
            settings.insert("deniedMcpServers".into(), Value::Array(denied));
        }
        Some(settings)
    }
}

/// `claudeToolSwitchSettings`.
fn switches(tools: &McpTools) -> Option<Map<String, Value>> {
    let mut settings = Map::new();
    if !tools.disabled_skills.is_empty() {
        let off = tools.disabled_skills.iter();
        let off = off.map(|name| (name.clone(), json!("off")));
        settings.insert("skillOverrides".into(), Value::Object(off.collect()));
    }
    if !tools.disabled_agent_servers.is_empty() {
        let denied = tools.disabled_agent_servers.iter();
        let denied = denied.map(|name| json!({ "serverName": name }));
        settings.insert("deniedMcpServers".into(), denied.collect());
    }
    (!settings.is_empty()).then_some(settings)
}

/// `mcpServerVariableRecord`: a secret that is not known here is left out.
fn variables(variables: &[McpServerVariable]) -> Value {
    let known = variables
        .iter()
        .filter(|variable| variable.value_redacted != Some(true) || !variable.value.is_empty());
    let entries = known.map(|variable| (variable.name.to_string(), json!(variable.value)));
    Value::Object(entries.collect())
}

fn user_server(transport: &McpServerTransport) -> Value {
    match transport {
        McpServerTransport::McpStdioTransport(stdio) => json!({
            "type": "stdio",
            "command": stdio.command,
            "args": stdio.args,
            "env": variables(&stdio.env),
        }),
        McpServerTransport::McpHttpTransport(http) => http_server(http),
    }
}

fn http_server(http: &McpHttpTransport) -> Value {
    let mut server = json!({
        "type": "http",
        "url": http.url,
        "headers": variables(&http.headers),
    });
    if let Some(oauth) = &http.oauth {
        server["oauth"] = json!({ "clientId": oauth.client_id });
        let secret = oauth.client_secret.as_ref().map(|secret| &secret.value);
        if let Some(secret) = secret.filter(|secret| !secret.is_empty()) {
            server["oauth"]["clientSecret"] = json!(secret);
        }
    }
    server
}

struct SubagentStart(String);

#[async_trait]
impl HookCallback for SubagentStart {
    async fn call(
        &self,
        _input: HookInput,
        _tool_use_id: Option<String>,
        _cancel: CancellationToken,
    ) -> Result<Option<Value>, HandlerError> {
        Ok(Some(json!({
            "hookSpecificOutput": {
                "hookEventName": "SubagentStart",
                "additionalContext": self.0,
            },
        })))
    }
}
