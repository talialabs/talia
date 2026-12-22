//! What the person may write next: Codex is asked in a turn it forgets
//! (`thread/sample`).

use std::io::Write;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_claude_events::{can_suggest_prompt, offerable_suggestion};
use talia_prims::js;
use talia_provider::{AdapterEvent, StartTurn};

use super::Shared;
use crate::events::{Step, Suggestion};
use crate::params::service_tier;

/// `PROMPT_SUGGESTION_INSTRUCTION`
const INSTRUCTION: &str = "Predict the human user's next message in their own words, under 20 words. Never mimic automatic notifications. If there's no clear follow-up, reply with nothing. Output only the message. Do not use tools.";

/// `promptSuggestionSource`: a steer has its own sender and attachments, and no
/// inline history.
fn source(suggestion: &Suggestion) -> Arc<StartTurn> {
    let Some(steer) = &suggestion.steer else {
        return Arc::clone(&suggestion.input);
    };
    let mut turn = StartTurn::clone(&suggestion.input);
    turn.message = (**steer).clone();
    turn.resume = false;
    turn.restart_continuation_of = None;
    turn.inline_context_length = None;
    Arc::new(turn)
}

/// What a sample used, for the usage page: Codex writes no rollout of it
/// (`CodexSampleUsage.record`). `Ok(None)` when Codex did not say.
fn receipt(
    suggestion: &Suggestion,
    answer: &Value,
    at: &str,
) -> Result<Option<String>, &'static str> {
    const WRONG: &str = "Codex reported usage nobody can read";
    // `Schema.optional(Schema.NullOr(Tokens))`
    let tokens = |key: &str| match &answer[key] {
        Value::Null => Ok(None),
        count => count.as_u64().map(Some).ok_or(WRONG),
    };
    let id = match answer.get("responseId") {
        None => "",
        Some(id) => id.as_str().ok_or(WRONG)?,
    };
    let (input, cached, output) = (
        tokens("inputTokens")?,
        tokens("cachedInputTokens")?,
        tokens("outputTokens")?,
    );
    let (Some(input), Some(cached), Some(output)) = (input, cached, output) else {
        return Ok(None);
    };
    if id.is_empty() {
        return Ok(None);
    }
    if cached > input {
        return Err(WRONG);
    }
    let selection = &suggestion.input.model_selection;
    let tier = { suggestion.tier.as_deref() }.or_else(|| service_tier(selection));
    let lines = [
        json!({ "type": "session_meta", "payload": { "id": suggestion.native_thread } }),
        json!({
            "type": "turn_context",
            "payload": { "model": selection.model, "turn_id": suggestion.turn },
        }),
        json!({
            "type": "event_msg",
            "payload": {
                "type": "thread_settings_applied",
                "thread_settings": { "service_tier": tier },
            },
        }),
        json!({
            "type": "token_usage_record",
            "timestamp": at,
            "payload": {
                "response_id": id,
                "usage": {
                    "input_tokens": input,
                    "cached_input_tokens": cached,
                    "output_tokens": output,
                },
            },
        }),
    ];
    let lines = lines.iter().map(|line| talia_json::stringify(line) + "\n");
    Ok(Some(lines.collect()))
}

impl Shared {
    /// `samplePromptSuggestion`. Older versions of Codex cannot do it, and it
    /// fails once the person writes again.
    pub(super) async fn suggest(self: Arc<Self>, suggestion: Suggestion) {
        let settings = self.adapter.host.settings.as_ref();
        let is_wanted = settings.is_some_and(|it| it.current().prompt_suggestions_enabled);
        let source = source(&suggestion);
        if !is_wanted || !can_suggest_prompt(&source) {
            return;
        }
        let params = json!({
            "threadId": suggestion.native_thread,
            "expectedTurnId": suggestion.turn,
            "turnTrigger": "automation",
            "prompt": INSTRUCTION,
            "effort": "low",
        });
        let answer = match self.client.request("thread/sample", Some(params)).await {
            Ok(answer) => answer,
            Err(error) => {
                tracing::debug!(%error, "Codex predicted no message");
                return;
            }
        };
        self.record_sample(&suggestion, &answer).await;
        let text = answer["text"].as_str().unwrap_or_default();
        let Some(text) = offerable_suggestion(&source, text) else {
            return;
        };
        let event = AdapterEvent::PromptSuggestion {
            thread: source.thread_id.clone(),
            run: source.run_id.clone(),
            text: text.to_owned(),
        };
        self.update(|_, _| Step {
            events: vec![event],
            ..Step::default()
        });
    }

    async fn record_sample(&self, suggestion: &Suggestion, answer: &Value) {
        let at = self.adapter.host.env.now().to_string();
        let lines = match receipt(suggestion, answer, &at) {
            Ok(Some(lines)) => lines,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(error, "the usage of a prediction is not recorded");
                return;
            }
        };
        let Ok(name) = js::encode_uri_component(&suggestion.native_thread) else {
            return;
        };
        // Two ids may differ only by case, which some disks do not keep apart.
        let id = self.adapter.id.as_str().bytes();
        let folder: String = id.map(|byte| format!("{byte:02x}")).collect();
        let samples = self.adapter.host.state_dir.join("usage/codex-samples");
        let folder = samples.join(folder);
        let written = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&folder)?;
            let file = folder.join(format!("{name}.jsonl"));
            let mut file = { std::fs::OpenOptions::new() }
                .append(true)
                .create(true)
                .open(file)?;
            file.write_all(lines.as_bytes())
        });
        match written.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "the usage of a prediction is not recorded"),
            Err(error) => tracing::warn!(%error, "the usage of a prediction is not recorded"),
        }
    }
}
