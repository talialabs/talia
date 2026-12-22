//! What a turn used (`CodexTurnTokenUsage.ts`). Codex reports the totals of a
//! thread; a turn's share is their growth.

use std::collections::HashMap;

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default)]
struct Totals {
    input: i64,
    cached: i64,
    created: Option<i64>,
    output: i64,
    reasoning: i64,
}

impl Totals {
    fn read(value: &Value) -> Self {
        let count = |key: &str| value[key].as_i64();
        Self {
            input: count("inputTokens").unwrap_or(0),
            cached: count("cachedInputTokens").unwrap_or(0),
            created: count("cacheWriteInputTokens"),
            output: count("outputTokens").unwrap_or(0),
            reasoning: count("reasoningOutputTokens").unwrap_or(0),
        }
    }

    fn is_below(&self, before: &Self) -> bool {
        self.input < before.input
            || self.cached < before.cached
            || self.output < before.output
            || self.reasoning < before.reasoning
    }

    fn since(&self, before: Option<&Self>, last: Self) -> Self {
        let Some(before) = before.filter(|before| !self.is_below(before)) else {
            return last;
        };
        Self {
            input: self.input - before.input,
            cached: self.cached - before.cached,
            created: self
                .created
                .zip(before.created)
                .map(|(now, before)| now - before)
                .filter(|grown| *grown >= 0),
            output: self.output - before.output,
            reasoning: self.reasoning - before.reasoning,
        }
    }
}

struct Used {
    totals: Totals,
    observed: bool,
    has_subagents: bool,
}

impl Default for Used {
    fn default() -> Self {
        Self {
            totals: Totals {
                created: Some(0),
                ..Totals::default()
            },
            observed: false,
            has_subagents: false,
        }
    }
}

/// The counts of one native thread.
#[derive(Default)]
pub(super) struct Usage {
    baseline: Option<Totals>,
    active: Option<String>,
    turns: HashMap<String, Used>,
}

impl Usage {
    pub fn begin(&mut self, turn: &str) {
        if self.active.as_deref() != Some(turn) {
            self.turns.clear();
            self.active = Some(turn.to_owned());
            self.turns.insert(turn.to_owned(), Used::default());
        }
    }

    /// Reads `thread/tokenUsage/updated`.
    pub fn report(&mut self, turn: &str, usage: &Value) {
        let now = Totals::read(&usage["total"]);
        if self.active.as_deref() != Some(turn) {
            // A finished turn may seed the baseline of a resumed thread, but a
            // lower total of it says nothing once the running turn reported.
            let observed = { self.active.as_ref() }
                .and_then(|active| self.turns.get(active))
                .is_some_and(|used| used.observed);
            let stale = self.baseline.is_some_and(|before| now.is_below(&before));
            if !(observed && stale) {
                self.baseline = Some(now);
            }
            return;
        }
        let grown = now.since(self.baseline.as_ref(), Totals::read(&usage["last"]));
        self.baseline = Some(now);
        let used = self.turns.entry(turn.to_owned()).or_default();
        used.observed |=
            grown.input > 0 || grown.cached > 0 || grown.output > 0 || grown.reasoning > 0;
        let sum = &mut used.totals;
        sum.input += grown.input;
        sum.cached += grown.cached;
        sum.output += grown.output;
        sum.reasoning += grown.reasoning;
        sum.created = sum
            .created
            .zip(grown.created)
            .map(|(sum, grown)| sum + grown);
    }

    /// `markSubagentUsage`: what its subagents used is not in its count.
    pub fn has_subagents(&mut self, turn: &str) {
        self.turns.entry(turn.to_owned()).or_default().has_subagents = true;
    }

    /// `completeCodexTurnTokenUsage`: `turnTokenUsage` of a finished turn.
    pub fn finish(&mut self, turn: &str, completed: bool, model: Option<&str>) -> Value {
        let used = self.turns.remove(turn);
        if self.active.as_deref() == Some(turn) {
            self.active = None;
        }
        let has_subagents = used.as_ref().is_some_and(|used| used.has_subagents);
        let mut record = match used.filter(|used| used.observed) {
            None => json!({
                "usageStatus": "unavailable",
                "usageScope": "main_agent",
                "hasSubagents": has_subagents,
            }),
            Some(Used { totals, .. }) => {
                let mut record = json!({
                    "usageStatus": if completed { "complete" } else { "partial" },
                    "usageScope": "main_agent",
                    "inputTokens": totals.input,
                    "cachedInputTokens": totals.input.min(totals.cached),
                    "outputTokens": totals.output,
                    "reasoningTokens": totals.output.min(totals.reasoning),
                    "hasSubagents": has_subagents,
                });
                if let Some(created) = totals.created {
                    record["cacheCreationTokens"] = json!(totals.input.min(created));
                }
                record
            }
        };
        if let Some(model) = model {
            record["models"] = json!([model]);
        }
        record
    }
}
