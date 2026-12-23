//! What a turn cost, from the `step-finish` parts of its own replies
//! (`OpenCodeTurnTokenUsageAccumulator`, `adapter.ts`).

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_model::Timestamp;

/// One `step-finish` part.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub id: String,
    tokens: Tokens,
}

#[derive(Debug, Clone, Copy, Default)]
struct Tokens {
    input: f64,
    output: f64,
    reasoning: f64,
    read: f64,
    write: f64,
}

impl Step {
    pub fn of(part: &Value) -> Self {
        let number = |value: &Value| value.as_f64().unwrap_or(0.0);
        let tokens = &part["tokens"];
        Self {
            id: part["id"].as_str().unwrap_or_default().to_owned(),
            tokens: Tokens {
                input: number(&tokens["input"]),
                output: number(&tokens["output"]),
                reasoning: number(&tokens["reasoning"]),
                read: number(&tokens["cache"]["read"]),
                write: number(&tokens["cache"]["write"]),
            },
        }
    }
}

/// Whose a reply of the model is: its parent is a prompt of this turn, or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ownership {
    Owned,
    Other,
    /// The reply names no parent yet.
    Unknown,
}

#[derive(Debug, Default)]
pub(crate) struct Usage {
    counted: HashSet<String>,
    pub prompts: HashSet<String>,
    pub replies: HashMap<String, Ownership>,
    /// Steps of replies whose owner is not known yet.
    pub waiting: HashMap<String, IndexMap<String, Step>>,
    total: Tokens,
    /// The newest counted step: what the next request starts from.
    pub last: Option<Step>,
    pub subagents: bool,
    /// Events may have been missed.
    pub broken: bool,
}

/// A number as JavaScript writes it: without a fraction when it is whole.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        #[allow(clippy::cast_possible_truncation)]
        return json!(value as i64);
    }
    json!(value)
}

impl Usage {
    /// Whether the step had not been counted before.
    pub fn count(&mut self, step: &Step) -> bool {
        if !self.counted.insert(step.id.clone()) {
            return false;
        }
        let tokens = step.tokens;
        self.total.input += tokens.input + tokens.read + tokens.write;
        self.total.read += tokens.read;
        self.total.write += tokens.write;
        self.total.output += tokens.output + tokens.reasoning;
        self.total.reasoning += tokens.reasoning;
        self.last = Some(step.clone());
        true
    }

    /// `turnTokenUsage` of a turn that is over.
    pub fn turn(&self, completed: bool) -> Value {
        if self.counted.is_empty() {
            return json!({
                "usageScope": "main_agent",
                "usageStatus": "unavailable",
                "hasSubagents": self.subagents,
            });
        }
        let complete = completed && !self.broken && self.waiting.is_empty();
        json!({
            "usageScope": "main_agent",
            "usageStatus": if complete { "complete" } else { "partial" },
            "inputTokens": number(self.total.input),
            "cachedInputTokens": number(self.total.read),
            "cacheCreationTokens": number(self.total.write),
            "outputTokens": number(self.total.output),
            "reasoningTokens": number(self.total.reasoning),
            "hasSubagents": self.subagents,
        })
    }

    /// `tokenUsage`: the context as the last step left it.
    pub fn context(&self, window: Option<f64>, at: Timestamp) -> Option<Value> {
        let tokens = self.last.as_ref()?.tokens;
        let input = tokens.input + tokens.read + tokens.write;
        Some(json!({
            "usedTokens": number(input + tokens.output),
            "maxTokens": window.map(number),
            "inputTokens": number(input),
            "cachedInputTokens": number(tokens.read),
            "outputTokens": number(tokens.output),
            "reasoningOutputTokens": number(tokens.reasoning),
            "updatedAt": at,
        }))
    }
}
