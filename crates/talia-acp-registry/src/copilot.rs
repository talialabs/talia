//! How GitHub Copilot names its subagents (`copilotAcp.ts`). A call starts one;
//! its words and calls arrive on the thread's own session, and only the
//! notifications Copilot sends when asked say whose they are and when one ends.

use std::collections::HashMap;

use serde_json::{Value, json};
use talia_acp::flavor::{Rewrite, SessionNotice, SubagentEnd, SubagentReport, SubagentStatus};
use talia_acp::js::Object;
use talia_acp::model::{CallStatus, ToolCall};

const META: &str = "github.com/copilot";
const EVENT: &str = "github.com/copilot/sessionEvent";

/// Asks for the notifications (`copilotClientCapabilitiesMeta`).
pub fn client_meta() -> Value {
    json!({
        META: {
            "events": [
                "subagent.started",
                "subagent.completed",
                "subagent.failed",
                "assistant.message_delta",
                "assistant.reasoning_delta",
                "session.compaction_complete",
                "assistant.turn_start",
                "assistant.idle",
                "tool.execution_start",
            ],
        },
    })
}

/// What a notification says of a session of the thread. Copilot keeps a prompt
/// open while an async shell of it runs (github/copilot-cli#5293), and tells
/// of no compaction the protocol's way.
pub fn notice(method: &str, params: &Value) -> Option<(String, SessionNotice)> {
    if method != EVENT || params.get("agentId").is_some() {
        return None;
    }
    let data = &params["data"];
    let notice = match params["type"].as_str()? {
        "session.compaction_complete" => {
            // Older builds say nothing of an outcome.
            let applied = data.get("outcome").is_none_or(|it| it == "applied");
            (data["success"] == true && applied).then_some(SessionNotice::Compacted)?
        }
        "assistant.turn_start" if data["aborted"] != true => SessionNotice::Working,
        "assistant.idle" if data["aborted"] != true => SessionNotice::Idle,
        _ => return None,
    };
    Some((params["sessionId"].as_str()?.to_owned(), notice))
}

/// The session talia keeps for the subagent of a call.
fn child(call: &str) -> String {
    format!("copilot-task:{call}")
}

/// `extractCopilotSubagentUpdate`
pub fn subagent(call: &ToolCall) -> Option<SubagentReport> {
    let input = call.data.get("rawInput")?;
    input["agent_type"].as_str()?;
    let prompt = input["prompt"].as_str()?;
    let background = input["mode"] == "background";
    let status = match call.status {
        Some(CallStatus::Failed) => SubagentStatus::Failed,
        Some(CallStatus::Completed) if !background => SubagentStatus::Completed,
        _ => SubagentStatus::Running,
    };
    let text = |key: &str| input[key].as_str().map(str::to_owned);
    let output = call
        .data
        .get("rawOutput")
        .and_then(|out| out["content"].as_str());
    Some(SubagentReport {
        task: call.id.clone(),
        prompt: prompt.to_owned(),
        title: text("description"),
        model: text("model"),
        status,
        session: Some(child(&call.id)),
        result: output
            .filter(|_| status != SubagentStatus::Running)
            .map(str::to_owned),
    })
}

/// The last piece of a reply or of thought, as the notification told it.
struct Delta {
    thought: bool,
    text: String,
    task: Option<String>,
}

/// What a session's notifications have said that an update still needs.
#[derive(Default)]
struct Attribution {
    delta: Option<Delta>,
    /// The launching call of each running subagent, by Copilot's name of it.
    tasks: HashMap<String, String>,
    /// What a call really is, which its `tool_call` flattens.
    identities: HashMap<String, Identity>,
}

impl Attribution {
    fn is_empty(&self) -> bool {
        self.delta.is_none() && self.tasks.is_empty() && self.identities.is_empty()
    }
}

enum Identity {
    Mcp { server: String, tool: String },
    Search,
}

/// `copilotToolIdentity`
fn identity(data: &Value) -> Option<Identity> {
    let text = |key: &str| data[key].as_str().map_or("", str::trim).to_owned();
    let (server, tool) = (text("mcpServerName"), text("mcpToolName"));
    if !server.is_empty() && !tool.is_empty() {
        return Some(Identity::Mcp { server, tool });
    }
    let name = data["toolName"].as_str()?;
    matches!(name, "glob" | "grep" | "rg").then_some(Identity::Search)
}

/// `makeCopilotSubagentRouting`
#[derive(Default)]
pub struct Routing {
    sessions: HashMap<String, Attribution>,
}

impl Routing {
    fn release(&mut self, session: &str) {
        if self
            .sessions
            .get(session)
            .is_some_and(Attribution::is_empty)
        {
            self.sessions.remove(session);
        }
    }

    /// The call whose subagent the update is of, and what the update lacks.
    fn attribute(&mut self, session: &str, update: &mut Value) -> Option<String> {
        let known = self.sessions.get_mut(session)?;
        match update["sessionUpdate"].as_str() {
            Some(kind @ ("agent_message_chunk" | "agent_thought_chunk")) => {
                let thought = kind == "agent_thought_chunk";
                let delta = known.delta.take();
                let content = &update["content"];
                let task = delta
                    .filter(|delta| delta.thought == thought)
                    .filter(|delta| content["type"] == "text" && content["text"] == *delta.text)
                    .and_then(|delta| delta.task);
                self.release(session);
                task
            }
            Some("tool_call" | "tool_call_update") => {
                let agent = update["_meta"][META]["agentId"].as_str();
                let task = agent.and_then(|agent| known.tasks.get(agent)).cloned();
                let call = update["toolCallId"].as_str()?.to_owned();
                let over = matches!(update["status"].as_str(), Some("completed" | "failed"));
                if let Some(identity) = known.identities.get(&call) {
                    match identity {
                        Identity::Search => update["kind"] = json!("search"),
                        Identity::Mcp { server, tool } => {
                            if !update["_meta"].is_object() {
                                update["_meta"] = json!({});
                            }
                            update["_meta"]["serverId"] = json!(server);
                            update["_meta"]["toolName"] = json!(tool);
                        }
                    }
                    if over {
                        known.identities.remove(&call);
                        self.release(session);
                    }
                }
                task
            }
            _ => None,
        }
    }
}

impl Rewrite for Routing {
    fn update(&mut self, params: &mut Object) -> bool {
        let Some(session) = params.get("sessionId").and_then(Value::as_str) else {
            return true;
        };
        let session = session.to_owned();
        let task = params
            .get_mut("update")
            .and_then(|update| self.attribute(&session, update));
        if let Some(task) = task {
            params.insert("sessionId".to_owned(), json!(child(&task)));
        }
        true
    }

    fn notified(&mut self, method: &str, params: &Value) -> Option<SubagentEnd> {
        if method != EVENT {
            return None;
        }
        let session = params["sessionId"].as_str()?;
        let kind = params["type"].as_str()?;
        let agent = params["agentId"].as_str();
        let data = &params["data"];
        let call = data["toolCallId"].as_str();
        match kind {
            "assistant.message_delta" | "assistant.reasoning_delta" => {
                let text = data["deltaContent"].as_str()?.to_owned();
                let known = self.sessions.entry(session.to_owned()).or_default();
                // Newer Copilots name a subagent's pieces by the agent alone.
                let task = match data["parentToolCallId"].as_str() {
                    Some(task) => Some(task.to_owned()),
                    None => agent.and_then(|agent| known.tasks.get(agent)).cloned(),
                };
                let thought = kind == "assistant.reasoning_delta";
                known.delta = Some(Delta {
                    thought,
                    text,
                    task,
                });
            }
            "subagent.started" => {
                let (agent, call) = (agent?, call?);
                let known = self.sessions.entry(session.to_owned()).or_default();
                known.tasks.insert(agent.to_owned(), call.to_owned());
            }
            "tool.execution_start" => {
                let (identity, call) = (identity(data)?, call?);
                let known = self.sessions.entry(session.to_owned()).or_default();
                known.identities.insert(call.to_owned(), identity);
            }
            "subagent.completed" | "subagent.failed" => {
                if let (Some(known), Some(agent)) = (self.sessions.get_mut(session), agent) {
                    known.tasks.remove(agent);
                    self.release(session);
                }
                // A background subagent ends only here.
                return Some(SubagentEnd {
                    session: child(call?),
                    status: if kind == "subagent.failed" {
                        SubagentStatus::Failed
                    } else {
                        SubagentStatus::Completed
                    },
                    result: data["error"].as_str().map(str::to_owned),
                });
            }
            _ => {}
        }
        None
    }
}
