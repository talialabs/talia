use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ExecutionNodeStatus as NodeStatus;
use talia_model::*;
use talia_rules::{self as rules, WorkStatus as _};

use crate::support::{check, id};

fn ids<'a, T: 'a>(records: impl IntoIterator<Item = &'a T>, id: impl Fn(&T) -> &str) -> Value {
    json!(records.into_iter().map(id).collect::<Vec<_>>())
}

fn session_ids(sessions: &[&ProviderSession]) -> Value {
    ids(sessions.iter().copied(), |session| session.id.as_str())
}

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_sessions.jsonl"), |case| {
        let r = || case.records();
        let per_run =
            |found: &dyn Fn(&Run) -> Value| Value::Array(r().runs.iter().map(found).collect());
        match case.function {
            "provider_thread_for_run" => per_run(&|run| {
                id(
                    rules::provider_thread_for_run(&r().provider_threads, run),
                    |thread| thread.id.to_string(),
                )
            }),
            "provider_turn_for_run" => per_run(&|run| {
                id(rules::provider_turn_for_run(r(), run), |turn| {
                    turn.id.to_string()
                })
            }),
            "latest_provider_turn_for_attempt" => {
                let attempts = [
                    None,
                    Some("attempt-1"),
                    Some("attempt-2"),
                    Some("attempt-3"),
                    Some("attempt-4"),
                ];
                json!(
                    attempts
                        .map(|attempt| {
                            let attempt = attempt.map(|a| RunAttemptId::new(a).expect("an id"));
                            id(
                                rules::latest_provider_turn_for_attempt(
                                    &r().provider_turns,
                                    attempt.as_ref(),
                                ),
                                |turn| turn.id.to_string(),
                            )
                        })
                        .to_vec()
                )
            }
            "provider_turn_capabilities" => per_run(&|run| {
                json!(rules::provider_turn_capabilities(
                    &r().provider_threads,
                    &r().provider_sessions,
                    run
                ))
            }),
            "is_delivered_provider_turn" => ids(
                r().provider_turns
                    .iter()
                    .filter(|turn| rules::is_delivered_provider_turn(turn)),
                |turn| turn.id.as_str(),
            ),
            "sessions_released_by_fresh_context" => Value::Array(
                std::iter::once(None)
                    .chain(r().provider_threads.iter().map(Some))
                    .map(|thread| {
                        session_ids(&rules::sessions_released_by_fresh_context(
                            &r().provider_sessions,
                            thread,
                        ))
                    })
                    .collect(),
            ),
            "unique_sessions" => {
                let twice: Vec<&ProviderSession> = r()
                    .provider_sessions
                    .iter()
                    .chain(r().provider_sessions.iter().rev())
                    .collect();
                json!(
                    rules::unique_sessions(&twice)
                        .iter()
                        .map(|session| (session.id.as_str(), session.status))
                        .collect::<Vec<_>>()
                )
            }
            "is_queued_provider_thread_placeholder" => ids(
                r().provider_threads
                    .iter()
                    .filter(|thread| rules::is_queued_provider_thread_placeholder(thread)),
                |thread| thread.id.as_str(),
            ),
            "is_listed_thread_lineage" => {
                json!(rules::is_listed_thread_lineage(&r().thread.lineage))
            }
            "is_work_active" => {
                json!(case.arg::<NodeStatus>("status").is_work_active())
            }
            other => panic!("no arm for {other}"),
        }
    });
}
