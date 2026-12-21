use serde_json::{Value, json};
use talia_model::ChatAttachment;
use talia_rules::{self as rules, GoalCommand};

use crate::support::check;

fn goal(command: Option<GoalCommand>) -> Value {
    match command {
        None => Value::Null,
        Some(GoalCommand::Show) => json!({ "type": "show" }),
        Some(GoalCommand::Clear) => json!({ "type": "clear" }),
        Some(GoalCommand::Pause) => json!({ "type": "pause" }),
        Some(GoalCommand::Resume) => json!({ "type": "resume" }),
        Some(GoalCommand::Set { objective }) => {
            json!({ "type": "set", "objective": objective })
        }
    }
}

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_messages.jsonl"), |case| {
        let text = case.text("text");
        let attachments: Vec<ChatAttachment> = case.arg("attachments");
        let a = &attachments;
        match case.function {
            "is_slash_command" => json!(rules::is_slash_command(text, a)),
            "is_compaction_command" => json!(rules::is_compaction_command(text, a)),
            "is_native_maintenance_command" => {
                json!(rules::is_native_maintenance_command(text, a))
            }
            "is_provider_sign_out_prompt" => json!(rules::is_provider_sign_out_prompt(text, a)),
            "parse_goal_command" => goal(rules::parse_goal_command(text, a)),
            "idle_compaction_of" => {
                let by_server =
                    case.text("createdBy") == "agent" && case.text("creationSource") == "server";
                json!(rules::idle_compaction_of(
                    text,
                    a,
                    case.arg("idleCompaction"),
                    by_server
                ))
            }
            other => panic!("no arm for {other}"),
        }
    });
}
