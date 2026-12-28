//! The server's own MCP server and the user's, as a CLI gets them:
//! `claudeMcpQueryOverrides` (`ClaudeAdapter.ts:2981-3118`).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_agent_names as names;
use talia_claude_cli::{HandlerError, HookCallback, HookInput};
use talia_contracts::{McpHttpTransport, McpServerTransport, McpServerVariable};
use talia_provider::{
    MCP_SERVER, McpCapability, McpSession, McpTools, RuntimePolicy, USER_ACTION_INSTRUCTIONS,
};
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
    /// By the setting for feedback; empty where it is off.
    feedback: std::collections::BTreeMap<String, String>,
}

/// As upstream has them: [`names::text`] makes them talia's once it is known
/// which tools are missing.
static TEXTS: LazyLock<Texts> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/mcp-instructions.json"))
        .expect("the embedded texts are generated and tested")
});

/// What a CLI with the server's tools is told about sending feedback.
pub fn feedback_line(mode: &str) -> Option<Cow<'static, str>> {
    let line = TEXTS.feedback.get(mode)?;
    (!line.is_empty()).then(|| names::text(line))
}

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
    /// Upstream's tools the server does not offer yet.
    missing: BTreeSet<&'static str>,
}

impl Mcp {
    /// Whether the session has the server's browser tools.
    pub fn has_browser(&self) -> bool {
        self.browser
    }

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
            .filter(|(name, _)| name != MCP_SERVER && name != names::STORED_SERVER)
            .collect();
        servers.push((MCP_SERVER.to_owned(), own));
        Self {
            allowed_tools: if is_read_only(policy) {
                let tools = TEXTS.read_only_tools.iter();
                tools
                    .map(|tool| names::shown_call(tool).into_owned())
                    .collect()
            } else {
                vec![format!("mcp__{MCP_SERVER}__*")]
            },
            servers,
            settings: switches(&session.tools),
            browser: session.capabilities.contains(&McpCapability::Preview),
            device: session.capabilities.contains(&McpCapability::Device),
            missing: session.missing_tools.clone(),
        }
    }

    /// What goes after the runtime instructions, in the same paragraph.
    pub fn instructions(&self) -> String {
        let mut text = format!("\n\n{}\n\n{}", names::WHOSE_TOOLS, names::ASK_CLAUDE);
        text.push_str(&offered(&TEXTS.general, &self.missing));
        for part in self.for_subagents() {
            text.push_str(&format!("\n{part}\n"));
        }
        let own = offered(USER_ACTION_INSTRUCTIONS, &self.missing);
        if !own.is_empty() {
            text.push_str(&format!("\n{own}\n"));
        }
        names::text(&text).into_owned()
    }

    fn for_subagents(&self) -> impl Iterator<Item = Cow<'static, str>> {
        let browser = self.browser.then_some(TEXTS.browser.as_str());
        let device = self.device.then_some(TEXTS.device.as_str());
        let parts = browser.into_iter().chain(device);
        let parts = parts.map(|part| offered(part, &self.missing));
        parts.filter(|part| !part.is_empty())
    }

    /// Claude's own subagents start from their task, not from the session's
    /// system prompt, so a hook tells them.
    pub fn subagent_hook(&self) -> Option<Arc<dyn HookCallback>> {
        let parts: Vec<_> = self.for_subagents().collect();
        (!parts.is_empty()).then(|| {
            let text = parts.join("\n\n");
            Arc::new(SubagentStart(names::text(&text).into_owned())) as _
        })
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

/// A text without what speaks of tools that are not offered: the lines that
/// name one in backticks, and the headings that are left with nothing under
/// them. With none of its tools missing it is the text as it is.
pub fn offered<'a>(text: &'a str, missing: &BTreeSet<&str>) -> Cow<'a, str> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut keep: Vec<bool> = lines
        .iter()
        .map(|line| !names_one_of(line, missing))
        .collect();
    if keep.iter().all(|kept| *kept) {
        return Cow::Borrowed(text);
    }
    for (at, line) in lines.iter().enumerate() {
        let Some(level) = heading(line) else {
            continue;
        };
        let under = lines.iter().zip(&keep).skip(at + 1);
        let mut under =
            under.take_while(|(line, _)| heading(line).is_none_or(|below| below > level));
        let filled = under.any(|(line, kept)| *kept && !line.is_empty() && heading(line).is_none());
        keep[at] = filled;
    }
    let mut out: Vec<&str> = Vec::new();
    // Blank lines that only met because something between them went are one.
    let mut removed = false;
    for (line, kept) in lines.into_iter().zip(keep) {
        if !kept {
            removed = true;
        } else if !(removed && line.is_empty() && out.last() == Some(&"")) {
            removed &= line.is_empty();
            out.push(line);
        }
    }
    if out.iter().all(|line| line.is_empty()) {
        return Cow::Borrowed("");
    }
    Cow::Owned(out.join("\n"))
}

fn heading(line: &str) -> Option<usize> {
    let level = line.len() - line.trim_start_matches('#').len();
    (level > 0).then_some(level)
}

/// Whether a code span of the line names one of the tools. `preview_*` stands
/// for every tool that starts so.
fn names_one_of(line: &str, tools: &BTreeSet<&str>) -> bool {
    let prefix = format!("mcp__{}__", names::STORED_SERVER);
    let spans = line.split('`').skip(1).step_by(2);
    spans
        .flat_map(|span| span.split(|c: char| !(c.is_ascii_alphanumeric() || "_*-".contains(c))))
        .map(|word| word.strip_prefix(&prefix).unwrap_or(word))
        .any(|word| match word.strip_suffix('*') {
            Some(start) if !start.is_empty() => tools.iter().any(|tool| tool.starts_with(start)),
            _ => tools.contains(word),
        })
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
        // Talia's own takes the place of the agent's server of that name.
        let denied = tools.disabled_agent_servers.iter();
        let denied = denied.filter(|name| *name != MCP_SERVER);
        let denied = denied.map(|name| json!({ "serverName": name }));
        settings.insert("deniedMcpServers".into(), denied.collect());
    }
    (!settings.is_empty()).then_some(settings)
}

/// `mcpServerVariableRecord`: a secret that is not known here is left out.
pub fn variables(variables: &[McpServerVariable]) -> Value {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn every_tool() -> BTreeSet<&'static str> {
        static CATALOGUE: LazyLock<Vec<Value>> = LazyLock::new(|| {
            [
                include_str!("../../talia-mcp/data/tools.json"),
                // Those behind a flag.
                include_str!("../../talia-mcp/data/widget-tools.json"),
            ]
            .into_iter()
            .flat_map(|file| {
                serde_json::from_str::<Vec<Value>>(file).expect("the catalogue is a list")
            })
            .collect()
        });
        CATALOGUE
            .iter()
            .filter_map(|entry| entry["tool"]["name"].as_str())
            .collect()
    }

    fn texts() -> [&'static str; 3] {
        [&TEXTS.general, &TEXTS.browser, &TEXTS.device]
    }

    #[test]
    fn with_every_tool_offered_the_texts_are_upstreams() {
        for text in texts() {
            assert_eq!(offered(text, &BTreeSet::new()), text);
        }
    }

    #[test]
    fn nothing_is_said_of_a_tool_that_is_not_offered() {
        let missing = every_tool();
        for tool in &missing {
            for text in texts() {
                let left = offered(text, &missing);
                assert!(!left.contains(&format!("`{tool}`")), "{tool}: {left}");
                assert!(
                    !left.contains(&format!("mcp__{}__{tool}", names::STORED_SERVER)),
                    "{tool}"
                );
            }
        }
        assert_eq!(offered(USER_ACTION_INSTRUCTIONS, &missing), "");
        assert_eq!(offered(&TEXTS.browser, &missing), "");
        assert_eq!(offered(&TEXTS.device, &missing), "");
        let general = offered(&TEXTS.general, &missing);
        assert!(!general.contains("preview_*"), "{general}");
        assert!(!general.contains("### "), "{general}");
        assert!(!general.contains("\n\n\n\n"), "{general}");
        assert!(general.starts_with("\n\n## T3 Code orchestration\n\nOrdinary coding"));
        let shown = names::text(&general);
        assert!(shown.starts_with("\n\n## talia orchestration\n\nOrdinary coding"));
    }

    /// Upstream says it with its `home_widgets` flag, which is when the tool is there.
    #[test]
    fn the_line_on_widgets_goes_with_the_tool() {
        let line = "- A widget for the user's own phone Home Screen: `t3_widget_set`";
        assert!(TEXTS.general.contains(line));
        let without = offered(&TEXTS.general, &BTreeSet::from(["t3_widget_set"]));
        assert!(!without.contains("t3_widget_set"));
        assert_eq!(without.lines().count() + 1, TEXTS.general.lines().count());
    }

    #[test]
    fn a_line_comes_back_with_its_tool() {
        let mut missing = every_tool();
        missing.remove("t3_background_wait");
        let general = offered(&TEXTS.general, &missing);
        assert!(general.contains("### Background work you wait on\n\nTo wait for"));
        assert!(!general.contains("### Visuals and preview"));
    }

    #[test]
    fn a_session_is_told_no_old_name() {
        let texts = &*TEXTS;
        let mut told = vec![&texts.general, &texts.browser, &texts.device];
        told.extend(texts.feedback.values());
        let own = USER_ACTION_INSTRUCTIONS.to_owned();
        told.push(&own);
        for text in told {
            assert_eq!(names::old_name(&names::text(text)), None, "{text}");
        }
    }
}
