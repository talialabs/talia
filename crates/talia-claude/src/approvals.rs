//! What a person is asked when Claude wants to use a tool, and what their
//! answer means to Claude. The asking itself is in `session/permissions.rs`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};
use talia_claude_cli::{
    DecisionClassification, PermissionMode, PermissionResult, PermissionUpdate,
    ToolPermissionRequest,
};
use talia_model::ProviderApprovalDecision;
use talia_prims::js;

pub const CANCELLED: &str = "User cancelled tool execution.";

/// `providerRequestKindFromClaudeTool`.
pub fn request_kind(tool: &str) -> &'static str {
    let name: String = js::to_lower_case(tool)
        .chars()
        .filter(|ch| !js::is_js_whitespace(*ch) && !matches!(ch, '_' | '-'))
        .collect();
    match name.as_str() {
        "edit" | "multiedit" | "notebookedit" | "write" => "file-change",
        "glob" | "grep" | "ls" | "read" => "file-read",
        _ => "command",
    }
}

/// `summarizeClaudeToolRequest`.
fn summary(tool: &str, input: &Value) -> String {
    let field = |names: &[&str]| {
        names
            .iter()
            .filter_map(|name| input.get(name)?.as_str())
            .map(js::trim)
            .find(|text| !text.is_empty())
    };
    let named = field(&["command", "cmd", "script"])
        .or_else(|| field(&["file_path", "path", "filename", "fileName"]));
    if let Some(text) = named {
        return format!("{tool}: {}", first_units(text, 400));
    }
    let text = match input {
        Value::String(text) => text.clone(),
        other => talia_json::stringify(other),
    };
    if js::utf16_len(&text) <= 400 {
        format!("{tool}: {text}")
    } else {
        format!("{tool}: {}...", first_units(&text, 397))
    }
}

/// The first UTF-16 units of a text, without half a character at the end.
fn first_units(text: &str, units: usize) -> &str {
    let mut taken = 0;
    let end = text
        .char_indices()
        .find(|(_, ch)| {
            taken += ch.len_utf16();
            taken > units
        })
        .map_or(text.len(), |(at, _)| at);
    &text[..end]
}

/// What the card asks. The command itself comes first: Claude's own texts only
/// sum it up.
pub fn prompt(request: &ToolPermissionRequest) -> String {
    request
        .input
        .get("command")
        .and_then(Value::as_str)
        .filter(|command| !js::trim(command).is_empty())
        .or(request.title.as_deref())
        .or(request.description.as_deref())
        .or(request.decision_reason.as_deref())
        .map_or_else(
            || summary(&request.tool_name, &request.input),
            str::to_owned,
        )
}

/// `util.stripVTControlCharacters`, trimmed: Claude's reasons can carry the
/// colours of its own prompt.
pub fn plain_reason(request: &ToolPermissionRequest) -> String {
    static ESCAPES: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:\x{1B}\][\s\S]*?(?:\x{07}|\x{1B}\x{5C}|\x{9C}))",
            r"|[\x{1B}\x{9B}][\[\]()#;?]*(?:[0-9]{1,4}(?:[;:][0-9]{0,4})*)?",
            r"[0-9A-PR-TZcf-nq-uy=><~]",
        ))
        .ok()
    });
    let reason = request.decision_reason.as_deref().unwrap_or("");
    let plain = match &*ESCAPES {
        Some(escapes) => escapes.replace_all(reason, ""),
        None => reason.into(),
    };
    js::trim(&plain).to_owned()
}

/// `claudeApprovalPresentation`: the optional fields of the card.
pub fn presentation(
    mode: PermissionMode,
    prompt: &str,
    request: &ToolPermissionRequest,
) -> Map<String, Value> {
    let mut fields = Map::new();
    let reason = plain_reason(request);
    if !reason.is_empty() && reason != prompt {
        fields.insert("reason".into(), reason.into());
    }
    // Full access allows all it can, so whatever still asks is something it
    // refused, by a rule or by a check of its own.
    if mode == PermissionMode::BypassPermissions {
        let cause = match request.matched_ask_rule {
            None => "provider_check",
            Some(_) => "ask_rule",
        };
        fields.insert("fullAccessOverride".into(), cause.into());
    }
    if request.suppress_always_allow_rule == Some(true) {
        fields.insert(
            "options".into(),
            json!([
                { "decision": "decline", "label": "Decline" },
                { "decision": "accept", "label": "Approve" },
            ]),
        );
    }
    fields
}

/// The answer to a command Claude's removal check stopped under full access,
/// where nobody is asked.
pub fn removal_refusal(request: &ToolPermissionRequest, active_mode: &str) -> Option<String> {
    if request.tool_name != "Bash"
        || active_mode != PermissionMode::BypassPermissions.as_str()
        || request.matched_ask_rule.is_some()
    {
        return None;
    }
    let reason = plain_reason(request);
    is_removal_warning(&reason).then(|| format!("Claude Code's removal safety check denied this command; the user did not reject it. The command did not run. Do not bypass the check by splitting the removal, putting it in a script, or using another tool or shell. If the warning below supplies a safe rewrite, use it and let the same check evaluate it. Otherwise continue the rest of the task without the removal and tell the user what you needed to delete and why. Warning: {reason}"))
}

fn is_removal_warning(reason: &str) -> bool {
    static WARNINGS: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i-u:^Dangerous rm(?:dir)?\b|\bdangerous removal\b)").ok());
    WARNINGS
        .as_ref()
        .is_some_and(|warnings| warnings.is_match(reason))
        || reason == "This shell -c script runs rm and could not be checked"
        || reason == "A permission rule denies a command in this shell -c script"
}

/// `permissionResultFromDecision`. Under an administrator's ceiling Claude
/// cannot switch its own mode.
pub fn result(
    request: &ToolPermissionRequest,
    decision: ProviderApprovalDecision,
    feedback: Option<&str>,
    managed_ceiling: bool,
) -> PermissionResult {
    use ProviderApprovalDecision as Decision;
    let for_session = decision == Decision::AcceptForSession;
    if for_session || decision == Decision::Accept {
        return PermissionResult::Allow {
            updated_input: Some(request.input.clone()),
            updated_permissions: for_session.then(|| session_updates(request, managed_ceiling)),
            classification: Some(if for_session {
                DecisionClassification::UserPermanent
            } else {
                DecisionClassification::UserTemporary
            }),
        };
    }
    let cancelled = decision == Decision::Cancel;
    let feedback = feedback.map(js::trim).filter(|text| !text.is_empty());
    PermissionResult::Deny {
        message: match feedback {
            Some(feedback) => format!("The user declined this tool call and said:\n{feedback}"),
            None if cancelled => CANCELLED.to_owned(),
            None => "User declined tool execution.".to_owned(),
        },
        interrupt: cancelled,
        classification: Some(DecisionClassification::UserReject),
    }
}

/// `toSessionPermissionUpdates`: Claude's suggestions, for this session only.
fn session_updates(
    request: &ToolPermissionRequest,
    managed_ceiling: bool,
) -> Vec<PermissionUpdate> {
    let updates: Vec<_> = request
        .suggestions
        .iter()
        .flatten()
        .filter(|update| !managed_ceiling || update.kind() != Some("setMode"))
        .map(|update| update.clone().with_destination("session"))
        .collect();
    if !updates.is_empty() {
        return updates;
    }
    vec![PermissionUpdate(json!({
        "type": "addRules",
        "rules": [{ "toolName": request.tool_name }],
        "behavior": "allow",
        "destination": "session",
    }))]
}

/// `claudeUserInputQuestions`: the questions of `AskUserQuestion` that can be
/// shown.
pub fn questions(input: &Value) -> Vec<Value> {
    let text = |value: &Value, key: &str| -> Option<String> {
        let text = js::trim(value.get(key)?.as_str()?);
        (!text.is_empty()).then(|| text.to_owned())
    };
    let Some(Value::Array(questions)) = input.get("questions") else {
        return Vec::new();
    };
    questions
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| {
            let question = text(entry, "question")?;
            let header = text(entry, "header").unwrap_or_else(|| format!("Question {}", at + 1));
            let options: Vec<Value> = entry
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|option| {
                    let label = text(option, "label")?;
                    let description = text(option, "description").unwrap_or_else(|| label.clone());
                    let mut shown = json!({ "label": label, "description": description });
                    if let Some(Value::String(preview)) = option.get("preview") {
                        shown["preview"] = preview.as_str().into();
                    }
                    Some(shown)
                })
                .collect();
            Some(json!({
                "id": question,
                "header": header,
                "question": question,
                "options": options,
                "multiSelect": entry.get("multiSelect") == Some(&Value::Bool(true)),
            }))
        })
        .collect()
}

/// `claudeSdkUserInputAnswers`: Claude takes one text per question.
pub fn answers(given: &Value) -> Map<String, Value> {
    let Value::Object(given) = given else {
        return Map::new();
    };
    given
        .iter()
        .map(|(question, answer)| {
            let text = match answer {
                Value::Array(choices) => choices
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                Value::Object(_) => "[object Object]".to_owned(),
                other => talia_json::stringify(other),
            };
            (question.clone(), text.into())
        })
        .collect()
}

pub const COMPACT: &str = "Compact and continue";
pub const NEVER_ASK: &str = "Don't ask again";

/// What Claude's `resume_return` dialog is answered with. Files that were
/// attached to the choice stand under it.
#[must_use]
pub fn resume_choice(answer: Option<&str>) -> &'static str {
    match answer.and_then(|answer| answer.split("\n\n").next()) {
        Some(COMPACT) => "compact",
        Some(NEVER_ASK) => "never",
        _ => "continue",
    }
}

/// The question for Claude's `resume_return` dialog, as `AskUserQuestion` input,
/// and its text.
pub fn resume_question(payload: &Value) -> (Value, String) {
    let number = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_f64)
            .filter(|number| number.is_finite())
            .map_or(0.0, |number| number.floor().max(0.0))
    };
    let minutes = number("sessionAgeMinutes");
    let age = if minutes >= 60.0 {
        format!("{}h {}m", (minutes / 60.0).floor(), minutes % 60.0)
    } else {
        format!("{minutes}m")
    };
    let digits = number("estimatedTokens").to_string();
    let mut tokens = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            tokens.push(',');
        }
        tokens.push(digit);
    }
    let question = format!(
        "This session is {age} old and uses {tokens} tokens. Compact it before continuing?"
    );
    let option =
        |label: &str, description: &str| json!({ "label": label, "description": description });
    let input = json!({ "questions": [{
        "header": "Resume session",
        "question": question,
        "options": [
            option(COMPACT, "Resume with a summary and use fewer tokens."),
            option("Keep full history", "Resume without changing the conversation."),
            option(NEVER_ASK, "Keep full history and skip future resume prompts."),
        ],
        "multiSelect": false,
    }] });
    (input, question)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_with_a_file_resumes_as_the_choice_alone() {
        for (choice, chosen) in [(COMPACT, "compact"), (NEVER_ASK, "never"), ("", "continue")] {
            assert_eq!(resume_choice(Some(choice)), chosen);
            let with_file = format!("{choice}\n\nAttached file \"a.txt\": \"/files/a.txt\"");
            assert_eq!(resume_choice(Some(&with_file)), chosen);
        }
        assert_eq!(resume_choice(None), "continue");
    }
}
