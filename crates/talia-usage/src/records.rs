//! What the lines of a transcript used: here Claude's (`Drivers/claudeUsage.ts`),
//! the other agents' in `codex` and `pi`.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use talia_prims::DateTimeUtc;

/// Claude Code's model of messages that never reached the API.
pub(crate) const SYNTHETIC: &str = "<synthetic>";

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

    fn min(&self, other: &Self) -> Self {
        Self {
            input: self.input.min(other.input),
            cached: self.cached.min(other.cached),
            created: self.created.min(other.created),
            created_1h: self.created_1h.min(other.created_1h),
            output: self.output.min(other.output),
            reasoning: self.reasoning.min(other.reasoning),
        }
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

/// How fast the request was served, which sets its price.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Speed {
    #[default]
    Standard,
    Fast,
    Ultrafast,
}

/// Whose transcripts these are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Provider {
    Claude,
    Codex,
    Pi,
    Grok,
    Muse,
    OpenCode,
    Antigravity,
}

impl Provider {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Pi => "pi",
            Self::Grok => "grok",
            Self::Muse => "muse",
            Self::OpenCode => "opencode",
            Self::Antigravity => "antigravity",
        }
    }

    /// Where its sources are listed: transcripts before the agents that keep
    /// a database.
    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::Claude => 0,
            Self::Codex => 1,
            Self::Pi => 2,
            Self::Muse => 3,
            Self::Grok => 4,
            Self::OpenCode => 5,
            Self::Antigravity => 6,
        }
    }

    /// The agent of that name, of those that keep transcripts.
    pub(crate) fn of_transcripts(name: &str) -> Option<Self> {
        [Self::Claude, Self::Codex, Self::Pi, Self::Grok, Self::Muse]
            .into_iter()
            .find(|provider| provider.name() == name)
    }

    /// The only file name its transcripts have, where they have one.
    pub(crate) fn file_name(self) -> Option<&'static str> {
        match self {
            Self::Grok => Some("updates.jsonl"),
            Self::Muse => Some("session.jsonl"),
            _ => None,
        }
    }
}

/// Reads one transcript, a line at a time.
#[derive(Clone)]
pub(crate) enum Format {
    Claude,
    Codex(Box<crate::codex::State>),
    /// The session's id, from its first line.
    Pi(Arc<str>),
    Grok,
    Muse,
}

impl Format {
    pub(crate) fn of(provider: Provider) -> Self {
        match provider {
            Provider::Claude => Self::Claude,
            Provider::Codex => Self::Codex(Box::default()),
            Provider::Pi => Self::Pi("".into()),
            Provider::Grok => Self::Grok,
            Provider::Muse => Self::Muse,
            // Their usage is in databases, not in lines.
            Provider::OpenCode | Provider::Antigravity => Self::Claude,
        }
    }

    /// Whether a line can matter at all: most are long and do not.
    pub(crate) fn may_hold(&self, line: &[u8]) -> bool {
        let holds = |marker: &str| {
            let marker = marker.as_bytes();
            line.windows(marker.len()).any(|part| part == marker)
        };
        match self {
            Self::Claude => holds("\"usage\""),
            Self::Codex(_) => crate::codex::MARKERS.iter().any(|marker| holds(marker)),
            Self::Pi(_) => holds("\"usage\"") || holds("\"session\""),
            Self::Grok => holds("\"turn_completed\""),
            Self::Muse => holds("\"model_completed\"") || holds("\"automated_review_completed\""),
        }
    }

    pub(crate) fn feed(&mut self, line: &[u8], names: &mut Names, records: &mut Vec<Record>) {
        match self {
            Self::Claude => parse(line, names, records),
            Self::Codex(state) => state.feed(line, names, records),
            Self::Pi(session) => crate::pi::parse(line, session, names, records),
            Self::Grok => crate::grok::parse(line, names, records),
            Self::Muse => crate::muse::parse(line, names, records),
        }
    }

    /// When the lines that could not be counted were written.
    pub(crate) fn malformed(self) -> Vec<i64> {
        match self {
            Self::Codex(state) => state.into_malformed(),
            Self::Claude | Self::Pi(_) | Self::Grok | Self::Muse => Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Record {
    pub provider: Provider,
    pub at: i64,
    pub model: Arc<str>,
    /// The name the price list knows the model by, where that is another one.
    pub priced_as: Option<Arc<str>>,
    pub session: Arc<str>,
    pub totals: Totals,
    /// What the CLI itself says it cost.
    pub cost: Option<f64>,
    pub speed: Speed,
    /// How many requests of the model are summed in it, where that is known.
    pub calls: u64,
    /// The same for every copy of one message.
    pub key: Option<Box<str>>,
    /// The turn of a request whose rollout does not say its speed, until the
    /// history of turns here does.
    pub unresolved: Option<Arc<str>>,
}

impl Record {
    /// `mergeUsageCopies`: the first copy's time, model and session.
    pub(crate) fn merge(&mut self, copy: &Self) {
        self.totals = self.totals.max(&copy.totals);
        self.cost = match (self.cost, copy.cost) {
            (Some(held), Some(copy)) => Some(held.max(copy)),
            (held, copy) => held.or(copy),
        };
        self.calls = self.calls.max(copy.calls);
    }

    /// `smallestGrokCopy`: Grok writes a turn once and whole, so a larger
    /// copy is one added up wrongly.
    pub(crate) fn merge_smallest(&mut self, copy: &Self) {
        self.totals = self.totals.min(&copy.totals);
        self.cost = match (self.cost, copy.cost) {
            (Some(held), Some(copy)) => Some(held.min(copy)),
            (held, copy) => held.or(copy),
        };
        self.calls = match (self.calls, copy.calls) {
            (0, calls) | (calls, 0) => calls,
            (held, copy) => held.min(copy),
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
    pub(crate) fn of(&mut self, name: &str) -> Arc<str> {
        if let Some(name) = self.0.get(name) {
            return Arc::clone(name);
        }
        let name: Arc<str> = name.into();
        self.0.insert(Arc::clone(&name));
        name
    }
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
        provider: Provider::Claude,
        at: at.millis(),
        model: names.of(own),
        priced_as: None,
        session: names.of(line.session.as_str().unwrap_or_default()),
        totals: totals(usage),
        cost: line.cost.as_f64(),
        speed: match usage["speed"] == "fast" {
            true => Speed::Fast,
            false => Speed::Standard,
        },
        calls: 0,
        unresolved: None,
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
