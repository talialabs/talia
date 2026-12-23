use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ProviderTurnTokenUsage as TokenUsage;
use talia_model::*;
use talia_provider::{CompactionSource, CompactionStart};
use talia_rules::{self as rules, CompactionApply, CompactionMessage};

use crate::support::{Case, check};

#[test]
fn background_compaction_decides_as_upstream_does() {
    check(
        include_str!("../data/cases_background_compaction.jsonl"),
        answer,
    );
}

fn start(value: &Value) -> CompactionStart {
    CompactionStart {
        app_thread_id: serde_json::from_value(value["appThreadId"].clone())
            .expect("given by the case"),
        provider_thread_id: serde_json::from_value(value["providerThreadId"].clone())
            .expect("given by the case"),
    }
}

fn source(value: &Value) -> CompactionSource {
    let field = |name: &str| value[name].clone();
    CompactionSource {
        app_thread_id: serde_json::from_value(field("appThreadId")).expect("given by the case"),
        provider_thread_id: serde_json::from_value(field("providerThreadId"))
            .expect("given by the case"),
        provider_session_id: serde_json::from_value(field("providerSessionId"))
            .expect("given by the case"),
        provider_instance_id: serde_json::from_value(field("providerInstanceId"))
            .expect("given by the case"),
        source_native_thread_id: serde_json::from_value(field("sourceNativeThreadId"))
            .expect("given by the case"),
        model_selection: serde_json::from_value(field("modelSelection"))
            .expect("given by the case"),
        requires_unpinned_head: value["requiresUnpinnedHead"] == true,
        used_tokens_at_cut: value["usedTokensAtCut"]
            .as_u64()
            .expect("given by the case"),
    }
}

fn answer(case: &Case) -> Value {
    let args = case.args;
    let number = |value: &Value| value.as_u64();
    match case.function {
        "should_prepare_background_compaction" => {
            let usage: Option<TokenUsage> = case.arg("usage");
            json!(rules::should_prepare_background_compaction(
                usage.as_ref(),
                number(&args["sessionThreshold"]),
                number(&args["retained"]).expect("given by the case"),
            ))
        }
        "invalidates_background_compaction" => {
            let event = &args["event"];
            let kind = event["type"].as_str().expect("given by the case");
            let body = EventBody::from_json(kind, event["payload"].clone())
                .expect("a known type")
                .expect("a payload");
            let thread =
                serde_json::from_value(event["threadId"].clone()).expect("given by the case");
            let event = EventDraft::new(
                thread,
                Timestamp::from_epoch_millis(0).expect("given by the case"),
                body,
            );
            let made = (!args["source"].is_null()).then(|| source(&args["source"]));
            json!(rules::invalidates_background_compaction(
                &start(&args["start"]),
                made.as_ref(),
                &event,
            ))
        }
        "background_compaction_matches" => json!(rules::background_compaction_matches(
            &source(&args["source"]),
            &case.arg::<ProviderThread>("providerThread"),
            &case.arg::<Run>("run"),
        )),
        "provider_thread_usage_by_run" => {
            let runs: Vec<Run> = case.arg("runs");
            let attempts: Vec<RunAttempt> = case.arg("attempts");
            let turns: Vec<ProviderTurn> = case.arg("providerTurns");
            let items: Vec<TurnItem> = case.arg("turnItems");
            json!(rules::provider_thread_usage_by_run(
                &runs,
                &attempts,
                &turns,
                &items,
                &case.arg("providerThreadId"),
                number(&args["before"]).expect("given by the case"),
            ))
        }
        "background_compaction_token_counts" => {
            let prepared = &args["compaction"]["prepared"];
            let latest: Option<TokenUsage> = case.arg("latest");
            let counts = rules::background_compaction_token_counts(
                number(&prepared["afterTokenCount"]),
                number(&prepared["tokensAtCut"]),
                number(&args["compaction"]["usedTokensAtCut"]).expect("given by the case"),
                latest.as_ref(),
            );
            counts.map_or(
                Value::Null,
                |(before, after)| json!({"beforeTokenCount": before, "afterTokenCount": after}),
            )
        }
        "background_compaction_apply_reason" => {
            let prepared = &args["compaction"]["prepared"];
            let usage: Vec<TokenUsage> = case.arg("usageByRun");
            let usage: Vec<&TokenUsage> = usage.iter().collect();
            let message = match args["message"].as_str().expect("given by the case") {
                "compaction" => CompactionMessage::Compaction,
                "other_slash" => CompactionMessage::OtherSlash,
                _ => CompactionMessage::Normal,
            };
            let reason = rules::background_compaction_apply_reason(
                number(&prepared["afterTokenCount"]),
                number(&prepared["tokensAtCut"]),
                number(&args["compaction"]["usedTokensAtCut"]).expect("given by the case"),
                message,
                &usage,
                number(&args["sessionThreshold"]),
            );
            json!(reason.map(|reason| match reason {
                CompactionApply::Command => "compaction_command",
                CompactionApply::Due => "compaction_due",
                CompactionApply::DoesNotFit => "does_not_fit",
            }))
        }
        other => panic!("no function {other}"),
    }
}
