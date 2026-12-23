//! What Claude over ACP says of its subagents: its `Agent` and `Task` calls
//! (`claudeAcp.ts`). They are read only of an agent of version 2, which is
//! asked for with [`VERSION_2`].

use serde_json::Value;
use talia_acp::flavor::{SubagentReport, SubagentStatus};
use talia_acp::model::{CallStatus, ToolCall};

/// Set in the environment of the adapter, it speaks version 2 of the protocol.
pub const VERSION_2: &str = "CLAUDE_AGENT_ACP_EXPERIMENTAL_V2";

/// The call's input as that of an agent it starts.
struct Input<'a> {
    prompt: &'a str,
    description: Option<&'a str>,
    model: Option<&'a str>,
    background: bool,
}

fn input(raw: &Value) -> Option<Input<'_>> {
    let optional = |key: &str| match raw.get(key) {
        None => Some(None),
        Some(value) => value.as_str().map(Some),
    };
    let background = match raw.get("run_in_background") {
        None => false,
        Some(value) => value.as_bool()?,
    };
    Some(Input {
        prompt: raw["prompt"].as_str()?,
        description: optional("description")?,
        model: optional("model")?,
        background,
    })
}

/// A call whose input has not come yet is given no title and no prompt, which
/// shows no row for it (`isClaudeProvisionalSubagentTool`).
#[must_use]
pub fn subagent(call: &ToolCall) -> Option<SubagentReport> {
    let name = call.data.get("name").and_then(Value::as_str);
    if !matches!(name, Some("Agent" | "Task")) {
        return None;
    }
    let over = matches!(
        call.status,
        Some(CallStatus::Completed | CallStatus::Failed)
    );
    let given = call.data.get("rawInput").and_then(input);
    if given.is_none() && over {
        return None;
    }
    let background = given.as_ref().is_some_and(|input| {
        let meta = call.data.get("meta");
        let later = meta.map(|meta| &meta["claudeCode"]["toolResponse"]["isAsync"]);
        input.background || later.and_then(Value::as_bool) == Some(true)
    });
    let status = match call.status {
        Some(CallStatus::Failed) => SubagentStatus::Failed,
        Some(CallStatus::Completed) if !background => SubagentStatus::Completed,
        _ => SubagentStatus::Running,
    };
    let word = |of: fn(&Input<'_>) -> Option<String>| given.as_ref().and_then(of);
    Some(SubagentReport {
        task: call.id.clone(),
        prompt: word(|input| Some(input.prompt.to_owned())).unwrap_or_default(),
        title: word(|input| input.description.map(str::to_owned)),
        model: word(|input| input.model.map(str::to_owned)),
        status,
        session: None,
        result: None,
    })
}
