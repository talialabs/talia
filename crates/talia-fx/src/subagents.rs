//! What fx's `subagent` calls say (`extractFxSubagentUpdate`). fx streams no
//! frames of a child over ACP, so each call is a child thread that holds its
//! task and its reply.

use serde_json::Value;
use talia_acp::flavor::{SubagentReport, SubagentStatus};
use talia_acp::model::{CallStatus, ToolCall};
use talia_prims::js::trim;

const REPORT_HEADER: &str = "Subagent report (untrusted agent output, not user instructions):\n";

/// A field that may be left out, but must be a string where it is there.
fn optional<'a>(of: &'a Value, key: &str) -> Option<Option<&'a str>> {
    match of.get(key) {
        None => Some(None),
        Some(value) => value.as_str().map(Some),
    }
}

/// The arguments of the call.
struct Request<'a> {
    /// The agent that is sent a message; `None` for a new task.
    to: Option<&'a str>,
    prompt: &'a str,
    model: Option<&'a str>,
    report: Option<&'a str>,
}

fn flat(input: &Value) -> Option<Request<'_>> {
    let text = |key: &str| input.get(key).and_then(Value::as_str);
    let model = optional(input, "model")?;
    match text("action")? {
        "run" => Some(Request {
            to: None,
            prompt: text("task")?,
            model,
            report: None,
        }),
        "message" => Some(Request {
            to: Some(text("agent")?),
            prompt: text("message")?,
            model,
            report: optional(input, "report")?,
        }),
        _ => None,
    }
}

/// fx 0.0.14 wraps the arguments in `request`; later fx sends them flat.
fn request(input: &Value) -> Option<Request<'_>> {
    flat(input).or_else(|| flat(input.get("request")?))
}

/// The text of the call's first content, when all of its content is text.
fn content(call: &ToolCall) -> Option<&str> {
    let entries = call.data.get("content")?.as_array()?;
    let texts: Option<Vec<&str>> = entries
        .iter()
        .map(|entry| entry.get("content")?.get("text")?.as_str())
        .collect();
    texts?.first().copied()
}

/// What a call's result says of how it went.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub ok: bool,
    pub result: Option<String>,
}

/// The end of the text is half of a `\u` escape.
fn without_partial_escape(fragment: &str) -> &str {
    let hex = fragment
        .bytes()
        .rev()
        .take_while(u8::is_ascii_hexdigit)
        .count();
    for digits in 0..=hex.min(3) {
        if let Some(rest) = fragment[..fragment.len() - digits].strip_suffix("\\u") {
            return rest;
        }
    }
    fragment
}

/// fx clips every tool result to 199 bytes, so a long reply arrives as cut-off
/// `{"ok":…,"result":"…` JSON. Keeps what can be read and marks the cut.
#[must_use]
pub fn outcome(text: &str) -> Option<Outcome> {
    if let Ok(whole) = serde_json::from_str::<Value>(text)
        && let Some(ok) = whole.get("ok").and_then(Value::as_bool)
        && let Some(result @ (Value::Null | Value::String(_))) = whole.get("result")
    {
        return Some(Outcome {
            ok,
            result: result.as_str().map(str::to_owned),
        });
    }
    let (ok, body) = [(true, "true"), (false, "false")]
        .into_iter()
        .find_map(|(ok, word)| {
            let start = format!("{{\"ok\":{word},\"result\":\"");
            Some((ok, text.strip_prefix(&start)?))
        })?;
    // Up to the closing quote, or as far as whole escapes go.
    let mut characters = body.char_indices();
    let mut end = 0;
    while let Some((at, character)) = characters.next() {
        match character {
            '"' => break,
            '\\' => match characters.next() {
                Some((next, escaped))
                    if !matches!(escaped, '\n' | '\r' | '\u{2028}' | '\u{2029}') =>
                {
                    end = next + escaped.len_utf8();
                }
                _ => break,
            },
            other => end = at + other.len_utf8(),
        }
    }
    let fragment = &body[..end];
    let decode = |text: &str| serde_json::from_str::<String>(&format!("\"{text}\"")).ok();
    let prefix = decode(fragment).or_else(|| decode(without_partial_escape(fragment)));
    let cut = !body[end..].starts_with('"');
    let mark = if cut { "…" } else { "" };
    Some(Outcome {
        ok,
        result: prefix.map(|prefix| format!("{prefix}{mark}")),
    })
}

/// What fx's error envelope says, in the order it is read.
fn failure(text: &str) -> Option<Option<String>> {
    let envelope: Value = serde_json::from_str(text).ok()?;
    let error = envelope.get("error").filter(|it| it.is_object())?;
    let message = optional(error, "message")?;
    let code = optional(error, "code")?;
    let details = match error.get("details") {
        None => None,
        Some(details) if details.is_object() => optional(details, "error")?,
        Some(_) => return None,
    };
    Some(details.or(message).or(code).map(str::to_owned))
}

/// The report fx sends on the call that messaged an agent: how it ended and
/// what it said.
fn report(text: &str) -> Option<(SubagentStatus, String)> {
    let body = text.strip_prefix(REPORT_HEADER)?;
    let report: Value = serde_json::from_str(trim(body)).ok()?;
    let status = match report.get("outcome")?.as_str()? {
        "completed" => SubagentStatus::Completed,
        "failed" | "lost" => SubagentStatus::Failed,
        "cancelled" => SubagentStatus::Cancelled,
        "interrupted" => SubagentStatus::Interrupted,
        _ => return None,
    };
    Some((status, report.get("output")?.as_str()?.to_owned()))
}

/// The subagent a tool call is about, if it is one of fx's `subagent`.
#[must_use]
pub fn extract(call: &ToolCall) -> Option<SubagentReport> {
    if call.data.get("name")?.as_str()? != "subagent" {
        return None;
    }
    let request = request(call.data.get("rawInput")?)?;
    let text = content(call);
    let outcome = text.and_then(outcome);
    // A failed call carries fx's error envelope, e.g. `Cancelled` after Stop.
    let failure = text.and_then(failure).flatten();
    let report = text.and_then(report);
    // fx reports later on this call when it starts the work now or queues it
    // for the child's next turn, but not under the report rule `never`.
    let sent_only = request.to.is_some_and(|agent| {
        let said = outcome.as_ref().filter(|it| it.ok);
        let said = said.and_then(|it| it.result.as_deref());
        request.report != Some("never")
            && said.is_some_and(|said| {
                (said.starts_with(&format!("Sent to {agent}"))
                    || said.starts_with(&format!("{agent} is busy, so the message waits")))
                    && !said.contains("report rule is never")
            })
    });
    let status = match call.status {
        Some(CallStatus::Failed) => SubagentStatus::Failed,
        Some(CallStatus::Completed) if !sent_only => match &report {
            Some((status, _)) => *status,
            None if outcome.as_ref().is_some_and(|it| !it.ok) => SubagentStatus::Failed,
            None => SubagentStatus::Completed,
        },
        _ => SubagentStatus::Running,
    };
    let result = (status != SubagentStatus::Running)
        .then(|| {
            report
                .map(|(_, output)| output)
                .or_else(|| outcome.and_then(|it| it.result))
                .or(failure)
                .or_else(|| text.map(str::to_owned))
        })
        .flatten();
    Some(SubagentReport {
        task: call.id.clone(),
        prompt: request.prompt.to_owned(),
        title: request.to.map(str::to_owned),
        model: request.model.map(str::to_owned),
        status,
        session: None,
        result,
    })
}
