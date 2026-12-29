//! A file attached to the question whether an old session is compacted: the
//! server writes its line under the choice, and Claude still gets the choice.

use serde_json::json;
use talia_claude_cli::fake::Script;
use talia_prims::answer_files::line;

use crate::session::{Scripts, Session, Setup};

#[tokio::test]
async fn a_file_does_not_change_what_was_chosen() {
    for (choice, chosen) in [
        ("Compact and continue", "compact"),
        ("Don't ask again", "never"),
        ("Keep full history", "continue"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let scripts = Scripts::default();
        let ask = json!({"subtype": "request_user_dialog", "dialog_kind": "resume_return",
            "payload": {"sessionAgeMinutes": 135, "estimatedTokens": 123_456}});
        let answer = json!({"type": "control_response", "response": {"request_id": "ask",
            "response": {"behavior": "completed", "result": chosen}}});
        let script = Script::new().initialize().expect_user();
        let script = script.send(json!({"type": "system", "subtype": "init", "uuid": "u"}));
        let script = script.ask("ask", ask).expect(answer);
        scripts.push(script.send(json!({"type": "result", "subtype": "success",
            "is_error": false, "uuid": "r", "result": ""})));
        let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
        session.start(&json!({"text": "Go on"})).await;
        let card = session
            .until(|event| event["turnItem"]["type"] == "user_input_request")
            .await["turnItem"]
            .clone();
        let question = &card["questions"][0];
        let file = line("file", "a.pdf", "/files/a.pdf", Some("/files/a.txt")).unwrap();
        let answers = json!({question["id"].as_str().unwrap(): format!("{choice}\n\n{file}")});
        session
            .respond(&json!({ "answers": answers }))
            .await
            .unwrap();
        session.terminal().await;
    }
}
