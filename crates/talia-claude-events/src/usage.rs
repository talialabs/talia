//! Token counts: what a turn was billed (`ClaudeTurnTokenUsage.ts`) and how
//! full the context is.

use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value, json};
use talia_contracts::{
    ContextBreakdownEntry, ContextBreakdownKind, OrchestrationV2ProviderTurnTokenUsage,
    TurnTokenUsage,
};
use talia_model::Timestamp;

/// `Math.round` of a count that is a number and not negative.
pub(crate) fn count(value: Option<&Value>) -> Option<u64> {
    let number = value?.as_f64()?;
    (number.is_finite() && number >= 0.0).then(|| (number + 0.5).floor() as u64)
}

const BILLED: [&str; 4] = [
    "input_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
    "output_tokens",
];

/// Per model, input (with cache) and output tokens since the process started.
pub(crate) type Ledger = IndexMap<String, (u64, u64)>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LedgerUsage {
    pub input: u64,
    pub output: u64,
}

impl LedgerUsage {
    pub fn add(left: Option<Self>, right: Option<Self>) -> Option<Self> {
        let (left, right) = (left?, right?);
        Some(Self {
            input: left.input + right.input,
            output: left.output + right.output,
        })
    }
}

/// `None` when absent, empty or not understood.
pub(crate) fn ledger(model_usage: Option<&Value>) -> Option<Ledger> {
    let models = model_usage?.as_object().filter(|m| !m.is_empty())?;
    models
        .iter()
        .map(|(model, entry)| {
            let input = count(entry.get("inputTokens"))?
                + count(entry.get("cacheReadInputTokens")).unwrap_or(0)
                + count(entry.get("cacheCreationInputTokens")).unwrap_or(0);
            Some((model.clone(), (input, count(entry.get("outputTokens"))?)))
        })
        .collect()
}

/// What was added to a ledger. Unknown without both, or when a count shrank.
pub(crate) fn ledger_delta(before: Option<&Ledger>, after: Option<&Ledger>) -> Option<LedgerUsage> {
    let (before, after) = (before?, after?);
    let grew = before.iter().all(|(model, old)| {
        after
            .get(model)
            .is_some_and(|new| new.0 >= old.0 && new.1 >= old.1)
    });
    grew.then(|| {
        after
            .iter()
            .fold(LedgerUsage::default(), |sum, (model, new)| {
                let old = before.get(model).copied().unwrap_or_default();
                LedgerUsage {
                    input: sum.input + new.0 - old.0,
                    output: sum.output + new.1 - old.1,
                }
            })
    })
}

/// The context window of each model, as the CLI resolved it.
pub(crate) fn reported_windows(model_usage: Option<&Value>) -> Vec<(String, u64)> {
    let models = model_usage.and_then(Value::as_object);
    models
        .into_iter()
        .flatten()
        .filter_map(|(model, entry)| {
            let window = count(entry.get("contextWindow")).filter(|window| *window > 0)?;
            Some((model.clone(), window))
        })
        .collect()
}

/// `text` without a `[1m]` at its end, in any case.
pub(crate) fn without_1m_suffix(text: &str) -> &str {
    let cut = text.len().saturating_sub(4);
    match text.get(cut..) {
        Some(end) if end.eq_ignore_ascii_case("[1m]") => &text[..cut],
        _ => text,
    }
}

fn add_known(last: Option<&Value>, earlier: impl Iterator<Item = Option<u64>>) -> Option<Value> {
    let counts: Vec<u64> = std::iter::once(count(last))
        .chain(earlier)
        .flatten()
        .collect();
    if counts.is_empty() {
        last.cloned()
    } else {
        Some(counts.iter().sum::<u64>().into())
    }
}

fn thinking_tokens(usage: &Value) -> Option<&Value> {
    usage.get("output_tokens_details")?.get("thinking_tokens")
}

/// The usage of a result with that of the turn's segments a steer cut off.
fn with_earlier_segments(usage: &Value, earlier: &[Value]) -> Map<String, Value> {
    let mut total = usage.as_object().cloned().unwrap_or_default();
    if earlier.is_empty() {
        return total;
    }
    for field in BILLED {
        let sum = add_known(
            usage.get(field),
            earlier.iter().map(|segment| count(segment.get(field))),
        );
        match sum {
            Some(sum) => total.insert(field.to_owned(), sum),
            None => total.remove(field),
        };
    }
    let thinking = add_known(
        thinking_tokens(usage),
        earlier
            .iter()
            .map(|segment| count(thinking_tokens(segment))),
    );
    total.insert(
        "output_tokens_details".to_owned(),
        json!({ "thinking_tokens": thinking }),
    );
    total
}

/// What the turn's `result` said, for [`turn_token_usage`].
pub(crate) struct ResultUsage<'a> {
    pub success: bool,
    pub usage: Option<&'a Value>,
    pub local_command: bool,
}

/// `normalizeClaudeTurnTokenUsage`.
pub(crate) fn turn_token_usage(
    result: Option<&ResultUsage<'_>>,
    has_subagents: bool,
    completed: bool,
    earlier: &[Value],
    root_models: &IndexSet<String>,
    ledger: Option<LedgerUsage>,
) -> Option<TurnTokenUsage> {
    let mut fields = Map::new();
    let mut set = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    if !root_models.is_empty() {
        set("models", root_models.iter().cloned().collect());
    }
    if result.is_some_and(|result| result.local_command) {
        set("localCommand", true.into());
    }
    set("usageScope", "main_agent".into());
    set("hasSubagents", has_subagents.into());

    let last = result
        .and_then(|result| result.usage)
        .unwrap_or(&Value::Null);
    let usage = with_earlier_segments(last, earlier);
    let absent = |field: &str| usage.get(field).is_none_or(Value::is_null);
    let uncached = count(usage.get("input_tokens"));
    let cached = count(usage.get("cache_read_input_tokens"));
    let written = count(usage.get("cache_creation_input_tokens"));
    let output = count(usage.get("output_tokens"));
    let thinking = count(
        usage
            .get("output_tokens_details")
            .and_then(|details| details.get("thinking_tokens")),
    );
    let input = (|| {
        let part = |field: &str, known: Option<u64>| if absent(field) { Some(0) } else { known };
        Some(
            uncached?
                + part("cache_read_input_tokens", cached)?
                + part("cache_creation_input_tokens", written)?,
        )
    })();
    let known = [uncached, cached, written, output];
    let success = result.is_some_and(|result| result.success);
    if known.iter().all(Option::is_none) || (!success && known.iter().flatten().sum::<u64>() == 0) {
        set("usageStatus", "unavailable".into());
        return serde_json::from_value(Value::Object(fields)).ok();
    }

    if let (Some(ledger), Some(input), Some(output)) = (ledger, input, output)
        && ledger.input >= input
        && ledger.output >= output
    {
        set(
            "otherUsage",
            json!({ "inputTokens": ledger.input - input, "outputTokens": ledger.output - output }),
        );
    }
    if let Some(cached) = cached {
        set("cachedInputTokens", cached.into());
    }
    if let Some(written) = written {
        set("cacheCreationTokens", written.into());
    }
    if let (Some(thinking), Some(output)) = (thinking, output) {
        set("reasoningTokens", thinking.min(output).into());
    }
    let complete = completed
        && success
        && count(last.get("input_tokens")).is_some()
        && count(last.get("output_tokens")).is_some()
        && input.is_some()
        && BILLED.iter().all(|field| {
            last.get(field).is_none_or(Value::is_null) || count(last.get(field)).is_some()
        });
    set(
        "usageStatus",
        if complete { "complete" } else { "partial" }.into(),
    );
    if let Some(input) = input {
        set("inputTokens", input.into());
    }
    if let Some(output) = output {
        set("outputTokens", output.into());
    }
    serde_json::from_value(Value::Object(fields)).ok()
}

/// Input of one request, with what came from and went to the cache.
pub(crate) fn input_tokens(usage: &Value) -> u64 {
    count(usage.get("input_tokens")).unwrap_or(0)
        + count(usage.get("cache_creation_input_tokens")).unwrap_or(0)
        + count(usage.get("cache_read_input_tokens")).unwrap_or(0)
}

/// `message_delta` counts replace those of `message_start`, unless absent.
pub(crate) fn merge_stream_usage(current: &Value, delta: &Value) -> Value {
    let mut merged = current.as_object().cloned().unwrap_or_default();
    let present = |value: &Value, key: &str| value.get(key).filter(|v| !v.is_null()).cloned();
    if let Some(iterations) =
        present(delta, "iterations").or_else(|| present(current, "iterations"))
    {
        merged.insert("iterations".to_owned(), iterations);
    }
    for (key, otherwise) in [
        ("input_tokens", Value::from(0)),
        ("cache_creation_input_tokens", Value::Null),
        ("cache_read_input_tokens", Value::Null),
        ("output_tokens", Value::from(0)),
    ] {
        let value = count(delta.get(key))
            .or_else(|| count(current.get(key)))
            .map_or(otherwise, Value::from);
        merged.insert(key.to_owned(), value);
    }
    Value::Object(merged)
}

const AUTO_COMPACT_RESERVE: f64 = 33_000.0;

/// Claude compacts this many tokens into the context, when that is known.
fn auto_compact_threshold(window: &str, max_tokens: Option<u64>) -> Option<u64> {
    let window: f64 = window.trim().parse().ok()?;
    (window > 0.0 && max_tokens.is_none_or(|max| window < max as f64))
        .then_some((window - AUTO_COMPACT_RESERVE) as u64)
}

/// What a request used, or a count of the CLI after a compaction.
#[derive(Clone, Debug)]
pub(crate) enum ContextUsage {
    Request(Value),
    Tokens(u64),
}

/// `tokenUsage` of a running turn. `None` when nothing was measured.
pub(crate) fn context_usage(
    usage: &ContextUsage,
    max_tokens: Option<u64>,
    auto_compact_window: &str,
    requested_at: Option<Timestamp>,
    now: Timestamp,
) -> Option<OrchestrationV2ProviderTurnTokenUsage> {
    let threshold = auto_compact_threshold(auto_compact_window, max_tokens).map(Some);
    let request = match usage {
        ContextUsage::Tokens(tokens) => {
            return Some(OrchestrationV2ProviderTurnTokenUsage {
                used_tokens: *tokens,
                max_tokens: Some(max_tokens),
                input_tokens: None,
                cached_input_tokens: None,
                output_tokens: None,
                reasoning_output_tokens: None,
                prompt_cache_ttl_ms: None,
                auto_compact_threshold: threshold,
                prompt_cache_expires_at: None,
                breakdown: None,
                updated_at: now.to_string(),
            });
        }
        ContextUsage::Request(usage) => usage,
    };
    // After an advisor call the totals count the same context twice.
    let sample = request
        .get("iterations")
        .and_then(Value::as_array)
        .and_then(|iterations| {
            iterations
                .iter()
                .rfind(|iteration| iteration.get("type").and_then(Value::as_str) == Some("message"))
        })
        .unwrap_or(request);
    let input = input_tokens(sample);
    if input == 0 {
        return None;
    }
    let output = count(sample.get("output_tokens")).unwrap_or(0);
    let ttl = request.get("cache_creation").and_then(|cache| {
        let written = |key: &str| cache.get(key).and_then(Value::as_f64).unwrap_or(0.0) > 0.0;
        if written("ephemeral_1h_input_tokens") {
            Some(60 * 60_000)
        } else if written("ephemeral_5m_input_tokens") {
            Some(5 * 60_000)
        } else {
            None
        }
    });
    let expires = ttl.zip(requested_at).and_then(|(ttl, at)| {
        Timestamp::from_epoch_millis(at.epoch_millis() + ttl as i64).map(|at| at.to_string())
    });
    Some(OrchestrationV2ProviderTurnTokenUsage {
        used_tokens: input + output,
        max_tokens: Some(max_tokens),
        input_tokens: Some(Some(input)),
        cached_input_tokens: Some(Some(
            count(sample.get("cache_read_input_tokens")).unwrap_or(0),
        )),
        output_tokens: Some(Some(output)),
        reasoning_output_tokens: Some(Some(0)),
        prompt_cache_ttl_ms: ttl.map(Some),
        auto_compact_threshold: threshold,
        prompt_cache_expires_at: expires.map(Some),
        breakdown: None,
        updated_at: now.to_string(),
    })
}

/// The in-window rows of Claude's `/context`, from a `get_context_usage` reply.
/// A CLI that predates category ids reports none (`claudeContextBreakdown`).
pub fn breakdown(reply: &Value) -> Option<Vec<ContextBreakdownEntry>> {
    use ContextBreakdownKind as Kind;
    let categories = reply.get("categories")?.as_array()?;
    if !categories
        .iter()
        .any(|category| category.get("id").is_some())
    {
        return None;
    }
    let number = |value: &Value| value.get("tokens").and_then(Value::as_f64).unwrap_or(0.0);
    let round = |tokens: f64| (tokens + 0.5).floor().max(0.0) as u64;
    let mut tokens: IndexMap<Kind, u64> = IndexMap::new();
    for category in categories {
        if category.get("kind").and_then(Value::as_str) != Some("used") {
            continue;
        }
        let kind = match category.get("id").and_then(Value::as_str) {
            Some("system_prompt") => Kind::SystemPrompt,
            Some("system_tools") => Kind::SystemTools,
            Some("mcp_tools") => Kind::McpTools,
            Some("memory_files") => Kind::MemoryFiles,
            Some("skills") => Kind::Skills,
            Some("custom_agents") => Kind::CustomAgents,
            Some("messages") => Kind::Messages,
            _ => Kind::Other,
        };
        *tokens.entry(kind).or_default() += round(number(category));
    }
    // This server's own tools are told apart from other servers'.
    let own: f64 = reply
        .get("mcpTools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|tool| {
            tool.get("serverName").and_then(Value::as_str) == Some(talia_agent_names::SERVER)
                && tool.get("isLoaded") != Some(&Value::Bool(false))
        })
        .map(number)
        .sum();
    let own = round(own).min(tokens.get(&Kind::McpTools).copied().unwrap_or(0));
    if own > 0 {
        *tokens.entry(Kind::McpTools).or_default() -= own;
        *tokens.entry(Kind::T3Tools).or_default() += own;
    }
    Some(
        tokens
            .into_iter()
            .filter(|(_, tokens)| *tokens > 0)
            .map(|(kind, tokens)| ContextBreakdownEntry { kind, tokens })
            .collect(),
    )
}
