//! What the helpers of a subagent did (`orchestration.getNativeChildWork`). Only Antigravity runs
//! helpers that have no thread of their own, so only its subagents are asked about.

use serde_json::{Value, json};

use crate::client::calls::Call;

/// What the web app says of this call's own error, which has no words on the wire.
const FAILED: &str = "Failed to read the subagent's work.";

/// One helper a subagent started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Helper {
    pub conversation: String,
    /// What it is called, "Subagent" where the provider has no name for it.
    pub role: String,
    pub prompt: String,
    /// `None` where the provider has nothing to read for it yet.
    pub steps: Option<Vec<Step>>,
    /// Earlier steps were left out.
    pub truncated: bool,
}

/// One step of a helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub index: u64,
    /// Its kind, and how it stands unless it is done.
    pub title: String,
    /// Its tool calls, one a line; empty without any.
    pub calls: String,
    pub text: Option<String>,
}

#[must_use]
pub fn read(thread: &str) -> Call {
    Call::read(
        "orchestration.getNativeChildWork",
        json!({"threadId": thread}),
    )
}

/// The words for a refusal of [`read`].
#[must_use]
pub fn refused(tag: &str, text: &str) -> String {
    match tag {
        "OrchestrationV2GetNativeChildWorkError" => FAILED.to_owned(),
        _ => text.to_owned(),
    }
}

/// The helpers of an answer to [`read`]; `None` if it is not one.
#[must_use]
pub fn helpers(answer: &Value) -> Option<Vec<Helper>> {
    let children = answer["children"].as_array()?;
    children.iter().map(helper).collect()
}

fn helper(child: &Value) -> Option<Helper> {
    let role = child["role"].as_str()?;
    let role = if role.is_empty() { "Subagent" } else { role };
    let steps = match &child["steps"] {
        Value::Null => None,
        steps => Some(steps.as_array()?.iter().map(step).collect::<Option<_>>()?),
    };
    Some(Helper {
        conversation: child["conversationId"].as_str()?.to_owned(),
        role: role.to_owned(),
        prompt: child["prompt"].as_str()?.to_owned(),
        steps,
        truncated: child["truncated"].as_bool()?,
    })
}

fn step(step: &Value) -> Option<Step> {
    let mut title = label(step["type"].as_str()?);
    if let Some(status) = step["status"].as_str()
        && status != "DONE"
    {
        title = format!("{title} · {}", label(status));
    }
    let calls = step["toolCalls"].as_array()?.iter().map(|call| {
        let name = call["name"].as_str()?;
        Some(format!("{name} {}", call["input"].as_str()?))
    });
    Some(Step {
        index: step["index"].as_u64()?,
        title,
        calls: calls.collect::<Option<Vec<_>>>()?.join("\n"),
        text: step["text"].as_str().map(str::to_owned),
    })
}

/// `PLANNER_RESPONSE` as "Planner response" (`stepLabel`).
fn label(kind: &str) -> String {
    let words = kind.to_lowercase().replace('_', " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => words,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{helpers, refused};

    #[test]
    fn helpers_are_read_as_the_web_app_words_them() {
        let answer = json!({"children": [
            {"conversationId": "c1", "role": "", "prompt": "Count the oil", "truncated": true,
             "steps": [{"index": 3, "type": "PLANNER_RESPONSE", "status": "RUNNING", "text": null,
                 "toolCalls": [{"name": "read", "input": "a"}, {"name": "list", "input": "b"}]},
                {"index": 4, "type": "USER_INPUT", "status": "DONE", "text": "41", "toolCalls": []}]},
            {"conversationId": "c2", "role": "Keeper", "prompt": "", "truncated": false,
             "steps": null},
        ]});
        let found = helpers(&answer).expect("an answer");
        assert_eq!(found[0].role, "Subagent");
        let steps = found[0].steps.as_deref().expect("steps");
        assert_eq!(steps[0].title, "Planner response · Running");
        assert_eq!(steps[0].calls, "read a\nlist b");
        assert_eq!(steps[1].title, "User input");
        assert_eq!(steps[1].text.as_deref(), Some("41"));
        assert_eq!(found[1].steps, None);
        assert_eq!(helpers(&json!({})), None);
        assert_eq!(
            refused("OrchestrationV2GetNativeChildWorkError", "{}"),
            "Failed to read the subagent's work."
        );
    }
}
