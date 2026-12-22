//! Which of `agy`'s tool calls start subagents, and what they say about them
//! (`extractAntigravitySubagentUpdate`, `antigravitySubagentLaunches`). The
//! native tools name no session of the subagent; `swarm` does.

use serde_json::Value;
use talia_acp::flavor::{SubagentReport, SubagentStatus};
use talia_acp::model::{CallStatus, ToolCall};
use talia_prims::js::trim;

use crate::bounds;

/// The title of a batch whose launch text was never seen.
pub(crate) const BATCH_TITLE: &str = "Antigravity subagent batch";

/// `ANTIGRAVITY_SUBAGENT_TITLES`
const TITLES: [&str; 5] = [
    "Running start_subagent",
    "Run start_subagent?",
    "Running invoke_subagent",
    "Run invoke_subagent?",
    // agy 1.5 auto-approved calls.
    "Run invoke_subagent",
];

pub(crate) const SWARM_TOOLS: [&str; 4] = ["swarm", "post_message", "read_board", "swarm_wait"];

/// The tool input is untrusted: a huge `n` must not make a launch per worker.
const MAX_LAUNCHES: usize = 64;

#[derive(Clone)]
pub(crate) struct Launch {
    pub role: String,
    pub prompt: String,
}

/// A string that says something, trimmed.
fn said<'a>(record: Option<&'a Value>, key: &str) -> Option<&'a str> {
    let text = trim(record?.get(key)?.as_str()?);
    (!text.is_empty()).then_some(text)
}

pub(crate) fn meta(call: &ToolCall) -> Option<&Value> {
    let of = |key: &str| call.data.get(key).filter(|value| !value.is_null());
    of("meta").or_else(|| of("_meta"))
}

/// One of the `swarm` tools, and what it is asked to do
/// (`identifyAntigravitySwarmToolCall`).
pub(crate) fn swarm(call: &ToolCall) -> Option<(&'static str, Option<&str>)> {
    let own = meta(call).and_then(|meta| meta.get("antigravity")?.get("swarm"));
    let named = own.and_then(|own| own.get("tool")?.as_str());
    let named = SWARM_TOOLS.into_iter().find(|tool| Some(*tool) == named);
    let tool = named.or_else(|| {
        let title = trim(call.title.as_deref()?);
        SWARM_TOOLS.into_iter().find(|tool| {
            let asked = title.strip_prefix("Run ");
            title.strip_prefix("Running ") == Some(*tool)
                || asked == Some(*tool)
                || asked.and_then(|rest| rest.strip_suffix('?')) == Some(*tool)
        })
    })?;
    let fits = match call.kind.as_deref() {
        None | Some("other") => true,
        Some("read") => tool == "read_board",
        Some("think") => tool == "swarm_wait",
        Some(_) => false,
    };
    fits.then(|| {
        let action = said(own, "action").or_else(|| said(call.data.get("rawInput"), "action"));
        (tool, action)
    })
}

const SCHEDULES: [&str; 2] = ["Run schedule", "Running schedule"];
const CONTROLS: [&str; 6] = [
    "Run send_message",
    "Running send_message",
    "Run send_message?",
    "Run manage_subagents",
    "Running manage_subagents",
    "Run manage_subagents?",
];

fn is_schedule(call: &ToolCall) -> bool {
    call.title
        .as_deref()
        .is_some_and(|title| SCHEDULES.contains(&title))
}

/// A command the agent waits for, which reports while it runs. A daemon may
/// never end (`antigravityCommandOutlivesPrompt`).
pub(crate) fn is_awaited_command(call: &ToolCall) -> bool {
    let input = call.data.get("rawInput");
    let daemon = input.is_some_and(|input| input["IsDaemon"] == true);
    !is_schedule(call) && call.kind.as_deref() == Some("execute") && !daemon
}

/// Whether `agy` goes on with this after its prompt ends, and replies by itself
/// when it is done (`antigravityToolOutlivesPrompt`).
pub(crate) fn outlives_prompt(call: &ToolCall) -> bool {
    is_schedule(call) || is_awaited_command(call)
}

/// Whether the call can wake, park or kill a detached child
/// (`antigravityToolMayChangeOutlivingSubagents`).
pub(crate) fn may_change_outliving(call: &ToolCall) -> bool {
    let mcp = meta(call).is_some_and(|meta| meta["is_mcp_tool_call"] == true);
    let control = |title: &str| CONTROLS.contains(&trim(title));
    !mcp && (swarm(call).is_some() || call.title.as_deref().is_some_and(control))
}

/// Whether the call starts subagents (`classifyAntigravitySubagentToolCall`).
/// A tool of an MCP server that has the same name does not.
fn starts_subagents(call: &ToolCall) -> bool {
    if call.kind.as_deref().is_some_and(|kind| kind != "other") {
        return false;
    }
    let mcp = meta(call).is_some_and(|meta| meta["is_mcp_tool_call"] == true);
    if let Some((tool, action)) = swarm(call) {
        return tool == "swarm" && !mcp && action.is_some_and(|it| it.to_lowercase() == "add");
    }
    let title = call.title.as_deref();
    !mcp && title.is_some_and(|title| TITLES.contains(&title))
}

fn one_launch(input: &Value) -> Option<Launch> {
    Some(Launch {
        role: input.get("Role")?.as_str()?.to_owned(),
        prompt: input.get("Prompt")?.as_str()?.to_owned(),
    })
}

/// The workers a `swarm` call with `action: "add"` asks for.
fn swarm_launches(input: &Value) -> Option<Vec<Launch>> {
    let input = input.as_object()?;
    // A field that is there has to be what it says.
    let text = |key: &str| match input.get(key) {
        None => Some(""),
        Some(value) => value.as_str(),
    };
    let action = input.get("action")?.as_str()?;
    if trim(action).to_lowercase() != "add" {
        return None;
    }
    let (name, role, brief) = (text("name")?, text("role")?, text("brief")?);
    let asked = match input.get("n") {
        None => 0.0,
        Some(n) => n.as_f64()?,
    };
    let tasks = match input.get("tasks") {
        None => Vec::new(),
        Some(tasks) => tasks
            .as_array()?
            .iter()
            .map(|task| task.as_str().map(trim))
            .collect::<Option<Vec<_>>>()?,
    };
    let name = trim(name);
    let name = name.strip_prefix('@').unwrap_or(name);
    let brief = trim(brief);
    // Truncates as `Math.trunc`; what is below 1 is raised to it next.
    let asked = asked.clamp(0.0, MAX_LAUNCHES as f64) as usize;
    let count = tasks.len().max(asked).clamp(1, MAX_LAUNCHES);
    let suffix = if trim(role).is_empty() || role == "worker" {
        String::new()
    } else {
        format!(" ({})", trim(role))
    };
    let launches = (0..count).map(|index| {
        let task = tasks.get(index).copied().unwrap_or("");
        let prompt = match (brief, task) {
            (brief, "") => brief.to_owned(),
            ("", task) => task.to_owned(),
            (brief, task) => format!("{brief}\n\n{task}"),
        };
        let number = index + 1;
        let role = match (name, count) {
            ("", 1) => format!("Swarm worker{suffix}"),
            ("", _) => format!("Swarm worker {number}{suffix}"),
            (name, 1) => format!("@{name}{suffix}"),
            (name, _) => format!("@{name}-{number}{suffix}"),
        };
        Launch { role, prompt }
    });
    Some(launches.collect())
}

/// The arguments of `invoke_subagent` or of `swarm`
/// (`antigravitySubagentLaunches`). `agy` 1.5 launches one child per call with
/// a flat input; earlier releases send a batch.
pub(crate) fn launches(input: &Value) -> Option<Vec<Launch>> {
    let batch = input
        .get("Subagents")
        .and_then(Value::as_array)
        .filter(|batch| !batch.is_empty())
        .and_then(|batch| batch.iter().map(one_launch).collect::<Option<Vec<_>>>());
    batch
        .or_else(|| one_launch(input).map(|launch| vec![launch]))
        .or_else(|| swarm_launches(input))
}

/// The title and prompt of a batch (`describeAntigravitySubagentLaunches`).
pub(crate) fn describe(launches: &[Launch]) -> (String, String) {
    if let [only] = launches {
        return (only.role.clone(), only.prompt.clone());
    }
    let roles: Vec<&str> = launches.iter().map(|launch| launch.role.as_str()).collect();
    let prompts: Vec<String> = launches
        .iter()
        .map(|launch| format!("{}\n{}", launch.role, launch.prompt))
        .collect();
    (roles.join(", "), prompts.join("\n\n"))
}

/// What a tool call says about a subagent, if it starts one.
pub fn report(call: &ToolCall) -> Option<SubagentReport> {
    if !starts_subagents(call) {
        return None;
    }
    let input = call.data.get("rawInput");
    let output = call.data.get("rawOutput");
    let words = output
        .and_then(Value::as_str)
        .map(trim)
        .filter(|words| !words.is_empty())
        .map(|words| bounds::text(words, bounds::TEXT_LIMIT));
    let (title, prompt) = input
        .and_then(launches)
        .map(|launches| describe(&launches))
        .unzip();
    let status = match call.status {
        Some(CallStatus::Failed) => SubagentStatus::Failed,
        Some(CallStatus::Pending) => SubagentStatus::Pending,
        _ => SubagentStatus::Running,
    };
    let prompt = prompt
        .or_else(|| words.clone())
        .or_else(|| call.detail.clone())
        .or_else(|| call.title.clone())
        .unwrap_or_else(|| BATCH_TITLE.to_owned());
    Some(SubagentReport {
        task: call.id.clone(),
        prompt,
        title: Some(title.unwrap_or_else(|| BATCH_TITLE.to_owned())),
        model: said(output, "model")
            .or_else(|| said(input, "model"))
            .map(str::to_owned),
        status,
        session: said(output, "conversation_id").map(str::to_owned),
        result: words.filter(|_| status == SubagentStatus::Failed),
    })
}
