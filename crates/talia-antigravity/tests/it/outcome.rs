//! What the log of a session says became of a prompt, against what upstream
//! says of the same logs (`tests/oracle/outcome.mjs`).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use talia_acp::flavor::PromptOutcome;
use talia_antigravity::outcome::watch;

const SESSION: &str = "e6aba774-5472-4277-b6ee-27b2e05570a7";

fn append(profile: &std::path::Path, status: bool, steps: &Value, next: &mut i64) {
    let folder = profile.join("antigravity-acp/conversations");
    let database = Connection::open(folder.join(format!("{SESSION}.db"))).unwrap();
    let extra = if status {
        "status INTEGER, step_format INTEGER, "
    } else {
        ""
    };
    let table = format!(
        "CREATE TABLE IF NOT EXISTS steps (idx INTEGER PRIMARY KEY, step_type INTEGER, {extra}step_payload BLOB)"
    );
    database.execute(&table, []).unwrap();
    for step in steps.as_array().into_iter().flatten() {
        let payload = STANDARD.decode(step[1].as_str().unwrap()).unwrap();
        let kind = step[0].as_i64();
        if status {
            let insert = "INSERT INTO steps VALUES (?1, ?2, ?3, ?4, ?5)";
            let state = step[2].as_i64().unwrap_or(3);
            let format = step[3].as_i64().unwrap_or(0);
            let row = params![*next, kind, state, format, payload];
            database.execute(insert, row).unwrap();
        } else {
            let insert = "INSERT INTO steps VALUES (?1, ?2, ?3)";
            database
                .execute(insert, params![*next, kind, payload])
                .unwrap();
        }
        *next += 1;
    }
}

fn written(outcome: Option<PromptOutcome>) -> Value {
    match outcome {
        None => Value::Null,
        Some(PromptOutcome::Completed) => json!("completed"),
        Some(PromptOutcome::Failed(fault)) => {
            let mut failure = serde_json::to_value(&fault.failure).unwrap();
            // Upstream leaves out what it has nothing for.
            failure.as_object_mut().unwrap().retain(|key, value| {
                !value.is_null() || matches!(key.as_str(), "code" | "retryable")
            });
            let disposition = if fault.broken { "broken" } else { "reusable" };
            let mut written = json!({"failure": failure, "threadDisposition": disposition});
            if let Some(resume) = fault.resume_with {
                written["resumeWith"] = json!(resume);
            }
            written
        }
    }
}

#[test]
fn a_prompt_is_judged_as_upstream_judges_it() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/outcome.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path();
        std::fs::create_dir_all(profile.join("antigravity-acp/conversations")).unwrap();
        let status = case["status"] == true;
        let mut next = 0;
        if case["fresh"] != true {
            append(profile, status, &case["before"], &mut next);
        }
        let turn_start = case.get("steer").filter(|it| !it.is_null()).map(|steer| {
            let first = watch(profile, SESSION, None);
            append(profile, status, steer, &mut next);
            first
        });
        let check = watch(profile, SESSION, turn_start.as_ref());
        append(profile, status, &case["after"], &mut next);
        let reason = case["stopReason"].as_str().unwrap_or("end_turn");
        let now = (case["retired"] != true).then_some(0);
        let outcome = written(check.outcome(reason, now));
        assert_eq!(outcome, case["outcome"], "{}", case["name"]);
    }
}
