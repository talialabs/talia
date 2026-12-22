//! What one line of a Claude transcript used (`Drivers/claudeUsage.ts`).

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use talia_prims::DateTimeUtc;

/// Claude Code's model of messages that never reached the API.
const SYNTHETIC: &str = "<synthetic>";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Totals {
    pub input: u64,
    pub cached: u64,
    pub created: u64,
    /// The part of `created` that is kept for an hour.
    pub created_1h: u64,
    pub output: u64,
    /// Part of `output`.
    pub reasoning: u64,
}

impl Totals {
    pub(crate) fn prompt(&self) -> u64 {
        self.input + self.cached + self.created
    }

    pub(crate) fn all(&self) -> u64 {
        self.prompt() + self.output
    }

    pub(crate) fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.cached += other.cached;
        self.created += other.created;
        self.created_1h += other.created_1h;
        self.output += other.output;
        self.reasoning += other.reasoning;
    }

    /// Claude writes a message once for each of its blocks, with what it had
    /// used so far.
    fn max(&self, other: &Self) -> Self {
        Self {
            input: self.input.max(other.input),
            cached: self.cached.max(other.cached),
            created: self.created.max(other.created),
            created_1h: self.created_1h.max(other.created_1h),
            output: self.output.max(other.output),
            reasoning: self.reasoning.max(other.reasoning),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Record {
    pub at: i64,
    pub model: Arc<str>,
    pub session: Arc<str>,
    pub totals: Totals,
    /// What the CLI itself says it cost.
    pub cost: Option<f64>,
    pub fast: bool,
    /// The same for every copy of one message.
    pub key: Option<Box<str>>,
}

impl Record {
    /// `mergeUsageCopies`: the first copy's time, model and session.
    pub(crate) fn merge(&mut self, copy: &Self) {
        self.totals = self.totals.max(&copy.totals);
        self.cost = match (self.cost, copy.cost) {
            (Some(held), Some(copy)) => Some(held.max(copy)),
            (held, copy) => held.or(copy),
        };
    }
}

#[derive(Deserialize)]
struct Line {
    #[serde(default, rename = "type")]
    kind: Value,
    #[serde(default)]
    timestamp: Value,
    #[serde(default, rename = "requestId")]
    request: Value,
    #[serde(default, rename = "sessionId")]
    session: Value,
    #[serde(default, rename = "costUSD")]
    cost: Value,
    message: Message,
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    id: Value,
    #[serde(default)]
    model: Value,
    #[serde(default)]
    usage: Value,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a positive number, cut off as Math.trunc does"
)]
fn count(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| {
            let number = value.as_f64()?;
            (number > 0.0).then_some(number as u64)
        })
        .unwrap_or(0)
}

fn totals(usage: &Value) -> Totals {
    let output = count(&usage["output_tokens"]);
    Totals {
        input: count(&usage["input_tokens"]),
        cached: count(&usage["cache_read_input_tokens"]),
        created: count(&usage["cache_creation_input_tokens"]),
        created_1h: count(&usage["cache_creation"]["ephemeral_1h_input_tokens"]),
        output,
        reasoning: output.min(count(&usage["output_tokens_details"]["thinking_tokens"])),
    }
}

fn model(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|model| !model.is_empty() && *model != SYNTHETIC)
}

/// Keeps one copy of each model's and session's name.
#[derive(Default)]
pub(crate) struct Names(std::collections::HashSet<Arc<str>>);

impl Names {
    fn of(&mut self, name: &str) -> Arc<str> {
        if let Some(name) = self.0.get(name) {
            return Arc::clone(name);
        }
        let name: Arc<str> = name.into();
        self.0.insert(Arc::clone(&name));
        name
    }
}

/// Whether a line can hold a record at all: most are long and have none.
pub(crate) fn may_hold(line: &[u8]) -> bool {
    line.windows(7).any(|part| part == b"\"usage\"")
}

/// The records of a line: the message's own, and one for every question an
/// advisor of another model answered.
pub(crate) fn parse(line: &[u8], names: &mut Names, records: &mut Vec<Record>) {
    let Ok(line) = serde_json::from_slice::<Line>(line) else {
        return;
    };
    let usage = &line.message.usage;
    if line.kind != "assistant" || !(usage.is_object() || usage.is_array()) {
        return;
    }
    let at = line.timestamp.as_str().and_then(DateTimeUtc::parse);
    let (Some(at), Some(own)) = (at, model(&line.message.model)) else {
        return;
    };
    let key = match (line.message.id.as_str(), line.request.as_str()) {
        (None, None) => None,
        (id, request) => Some(format!(
            "{}:{}",
            id.unwrap_or_default(),
            request.unwrap_or_default()
        )),
    };
    let first = Record {
        at: at.millis(),
        model: names.of(own),
        session: names.of(line.session.as_str().unwrap_or_default()),
        totals: totals(usage),
        cost: line.cost.as_f64(),
        fast: usage["speed"] == "fast",
        key: key.as_deref().map(Into::into),
    };
    let advisors = usage["iterations"].as_array().into_iter().flatten();
    let asked = advisors
        .enumerate()
        .filter(|(_, advisor)| advisor["type"] == "advisor_message");
    let mut all = vec![first.clone()];
    for (index, advisor) in asked {
        let Some(other) = model(&advisor["model"]) else {
            continue;
        };
        all.push(Record {
            model: names.of(other),
            totals: totals(advisor),
            cost: None,
            key: key
                .as_ref()
                .map(|key| format!("{key}:advisor:{index}").into()),
            ..first.clone()
        });
    }
    records.append(&mut all);
}
