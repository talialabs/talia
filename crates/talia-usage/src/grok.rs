//! What one line of a Grok session's `updates.jsonl` used
//! (`usage/grokTranscriptUsage.ts`): a line for each turn that ended, with a
//! part for each model.

use serde_json::Value;

use crate::records::{Names, Provider, Record, Speed, Totals};

/// `costUsdTicks` of a dollar.
const TICKS_PER_DOLLAR: f64 = 10_000_000_000.0;

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a positive number, cut off as Math.trunc does"
)]
fn count(value: &Value) -> u64 {
    value
        .as_f64()
        .filter(|number| *number > 0.0)
        .map_or(0, |number| number as u64)
}

/// One `usage` object, of the turn or of a model in it.
struct Usage {
    totals: Totals,
    calls: u64,
    cost: Option<f64>,
}

fn usage(value: &Value) -> Option<Usage> {
    if !value.is_object() && !value.is_array() {
        return None;
    }
    // `inputTokens` holds the cached ones, as Codex's does.
    let cached = count(&value["cachedReadTokens"]);
    let created = count(&value["cacheCreationTokens"]);
    let output = count(&value["outputTokens"]);
    let totals = Totals {
        input: count(&value["inputTokens"]).saturating_sub(cached + created),
        cached,
        created,
        created_1h: 0,
        output,
        reasoning: output.min(count(&value["reasoningTokens"])),
    };
    let cost = value["costUsdTicks"]
        .as_f64()
        .filter(|ticks| *ticks >= 0.0)
        .map(|ticks| ticks / TICKS_PER_DOLLAR);
    Some(Usage {
        totals,
        calls: count(&value["modelCalls"]),
        cost,
    })
}

/// When the turn ended: the agent's time, else the line's, which may be in
/// seconds.
#[allow(clippy::cast_possible_truncation, reason = "kept to the millisecond")]
fn time(line: &Value) -> Option<i64> {
    let agent = line["params"]["_meta"]["agentTimestampMs"].as_f64();
    let millis = agent.or_else(|| {
        let time = line["timestamp"].as_f64()?;
        Some(if time > 1e12 { time } else { time * 1000.0 })
    })?;
    Some(millis as i64)
}

#[allow(clippy::cast_precision_loss, reason = "JavaScript counts in doubles")]
pub(crate) fn parse(line: &[u8], names: &mut Names, records: &mut Vec<Record>) {
    let Ok(line) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let params = &line["params"];
    let update = &params["update"];
    if update["sessionUpdate"] != "turn_completed" {
        return;
    }
    let (Some(at), Some(whole)) = (time(&line), usage(&update["usage"])) else {
        return;
    };
    let session = params["sessionId"].as_str().unwrap_or_default();
    // T3 Code's prompt ids start again with each Grok process.
    let prompt = update["prompt_id"].as_str();
    let record = |model: &str, part: &str, usage: &Usage, cost, calls, names: &mut Names| Record {
        provider: Provider::Grok,
        at,
        model: names.of(model),
        priced_as: None,
        session: names.of(session),
        totals: usage.totals,
        cost,
        speed: Speed::Standard,
        calls: if calls > 1 { calls } else { 0 },
        unresolved: None,
        key: prompt.map(|prompt| format!("{session}:{prompt}:{at}:{part}").into()),
    };
    let models: Vec<(&String, Usage)> = update["usage"]["modelUsage"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(model, _)| !model.is_empty())
        .filter_map(|(model, value)| Some((model, usage(value)?)))
        .filter(|(_, usage)| usage.totals.all() > 0)
        .collect();
    if models.is_empty() {
        if whole.totals.all() > 0 {
            records.push(record(
                "grok",
                "grok",
                &whole,
                whole.cost,
                whole.calls,
                names,
            ));
        }
        return;
    }
    // What the models that name no price of their own share of the turn's.
    let priced: f64 = models.iter().filter_map(|(_, usage)| usage.cost).sum();
    let unpriced: u64 = models
        .iter()
        .filter(|(_, usage)| usage.cost.is_none())
        .map(|(_, usage)| usage.totals.all())
        .sum();
    let rest = whole.cost.map(|cost| (cost - priced).max(0.0));
    let only = models.len() == 1;
    for (model, usage) in &models {
        let cost = usage.cost.or_else(|| {
            let rest = rest.filter(|_| unpriced > 0)?;
            Some(rest * (usage.totals.all() as f64 / unpriced as f64))
        });
        let calls = match usage.calls {
            0 if only => whole.calls,
            0 => 1,
            calls => calls,
        };
        records.push(record(model, model, usage, cost, calls, names));
    }
}
