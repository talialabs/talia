use serde_json::{Value, json};
use talia_model::*;
use talia_rules::{
    self as rules, CapabilityCheck, CapabilityUnsupported, ForkExecution, ForkSource, GoalCommand,
    HandoffStrategy, SteeringExecution,
};

use crate::support::check;

fn outcome<T>(result: Result<T, CapabilityUnsupported>, value: impl Fn(T) -> Value) -> Value {
    match result {
        Ok(found) => json!({ "ok": value(found) }),
        Err(error) => json!({
            "capability": error.capability.as_str(),
            "message": error.to_string(),
        }),
    }
}

#[test]
fn matches_upstream() {
    let command_id = CommandId::new("command-1").expect("an id");
    let thread_id = ThreadId::new("thread-1").expect("an id");
    let instance = ProviderInstanceId::new("claudeAgent").expect("an id");
    check(include_str!("../data/cases_policy.jsonl"), |case| {
        let check_of = |run: &dyn Fn(CapabilityCheck) -> Value| {
            let capabilities = case.capabilities();
            run(CapabilityCheck {
                command_id: &command_id,
                thread_id: &thread_id,
                provider_instance_id: &instance,
                capabilities: &capabilities,
            })
        };
        let unit = |()| Value::Null;
        match case.function {
            "resolve_message_dispatch" => json!(rules::resolve_message_dispatch(
                case.records(),
                &case.arg("mode"),
                case.arg("intent"),
                case.text("text"),
                &case.arg::<Vec<ChatAttachment>>("attachments"),
            )),
            "resolve_message_dispatch_intent" => {
                json!(rules::resolve_message_dispatch_intent(
                    case.records(),
                    &case.arg("mode"),
                    case.arg("intent"),
                ))
            }
            "unattended_steer_allowed" => json!(rules::unattended_steer_allowed(
                case.records(),
                &case.arg("targetRunId"),
                &case.arg("modelSelection"),
                case.flag("hasAttachments"),
            )),
            "ensure_queued_messages" => {
                check_of(&|check| outcome(check.ensure_queued_messages(), unit))
            }
            "decide_steering_execution" => check_of(&|check| {
                outcome(
                    check.decide_steering_execution(case.flag("forceRestart")),
                    |found| match found {
                        SteeringExecution::ActiveSteering => json!("active_steering"),
                        SteeringExecution::InterruptRestart => json!("interrupt_restart"),
                    },
                )
            }),
            "ensure_interrupt" => check_of(&|check| outcome(check.ensure_interrupt(), unit)),
            "ensure_native_fork" => check_of(&|check| {
                outcome(
                    check.ensure_native_fork(case.flag("fromSpecificTurn")),
                    unit,
                )
            }),
            "ensure_rollback" => check_of(&|check| outcome(check.ensure_rollback(), unit)),
            "ensure_context_handoff" => check_of(&|check| {
                let strategy = match case.text("strategy") {
                    "fork_delta_context" => HandoffStrategy::ForkDeltaContext,
                    "delta_context" => HandoffStrategy::DeltaContext,
                    _ => HandoffStrategy::FullThreadSummary,
                };
                outcome(check.ensure_context_handoff(strategy), unit)
            }),
            "decide_fork_execution" => check_of(&|check| {
                let source = ForkSource {
                    same_provider: case.flag("sameProvider"),
                    has_strong_native_source: case.flag("hasStrongNativeSource"),
                    has_native_turn_boundary: case.flag("hasNativeTurnBoundary"),
                    source_run_status: case.arg("sourceRunStatus"),
                    from_specific_turn: case.flag("fromSpecificTurn"),
                    source_busy: case.flag("sourceBusy"),
                };
                outcome(check.decide_fork_execution(source), |found| match found {
                    ForkExecution::NativeFork => json!("native_fork"),
                    ForkExecution::PortableContext => json!("portable_context"),
                })
            }),
            "can_fork_busy_source_natively" => {
                json!(rules::can_fork_busy_source_natively(
                    &case.capabilities(),
                    case.flag("hasNativeTurnBoundary")
                ))
            }
            "provider_switch_waits_for_turn" => {
                json!(rules::provider_switch_waits_for_turn(
                    &case.capabilities().turns
                ))
            }
            "goal_command_stops_active_run" => {
                let command = match case.text("type") {
                    "set" => GoalCommand::Set {
                        objective: "x".into(),
                    },
                    "resume" => GoalCommand::Resume,
                    "clear" => GoalCommand::Clear,
                    "pause" => GoalCommand::Pause,
                    _ => GoalCommand::Show,
                };
                json!(rules::goal_command_stops_active_run(
                    &command,
                    case.arg("goalStatus")
                ))
            }
            other => panic!("no arm for {other}"),
        }
    });
}
