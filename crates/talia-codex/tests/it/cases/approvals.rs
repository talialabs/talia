//! What Codex asks a person, and what it hears.

use serde_json::{Value, json};
use talia_model::RuntimeMode;
use talia_provider::RequestResponse;

use super::{ROOT, completes, each, ends};
use crate::codex::from;
use crate::play::{Play, soon};

const COMMAND: &str = "item/commandExecution/requestApproval";
const CHANGE: &str = "item/fileChange/requestApproval";
const PERMISSIONS: &str = "item/permissions/requestApproval";
const ELICIT: &str = "mcpServer/elicitation/request";

/// What every question of a turn says.
fn asking(turn: &str, item: &str, more: Value) -> Value {
    let mut params = json!({
        "threadId": ROOT.0, "turnId": turn, "itemId": item, "startedAtMs": 2,
    });
    let fields = params.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    params
}

async fn at_work(mode: RuntimeMode) -> Play {
    let mut play = Play::new().await;
    begins(&mut play, ROOT.1, mode).await;
    play
}

async fn begins(play: &mut Play, turn: &str, mode: RuntimeMode) {
    let mut input = play.input(turn);
    input.runtime_policy.runtime_mode = mode;
    play.start_with(input, turn).await;
}

/// The question that was shown last, and its row.
async fn shown(play: &mut Play) -> (Value, Value) {
    let request = play.requests().await.pop().unwrap();
    let mut rows = play.latest("approval_request").await;
    rows.retain(|row| row["requestId"] == request["id"]);
    (request, rows.pop().unwrap())
}

// 1064
#[tokio::test]
async fn a_lasting_yes_is_offered_where_it_can_be_kept() {
    for (server, is_offered) in [("t3-code-direct", false), ("deploys", true)] {
        let mut play = at_work(RuntimeMode::ApprovalRequired).await;
        let params = json!({
            "threadId": ROOT.0, "turnId": ROOT.1, "serverName": server, "mode": "form",
            "message": format!("Allow the {server} MCP server to run tool \"delegate_task\"?"),
            "_meta": { "persist": ["session", "always"] },
            "requestedSchema": { "type": "object", "properties": {} },
        });
        play.asks("1", ELICIT, params).await;
        let (request, row) = shown(&mut play).await;
        let options = row["options"].as_array().unwrap();
        let decisions = each(options, "decision");
        assert!(decisions.contains(&&json!("acceptForSession")));
        assert_eq!(decisions.contains(&&json!("acceptAlways")), is_offered);
        play.decides(&request, "cancel").await;
        assert_eq!(play.codex.answer("1").await["action"], "cancel");
    }
}

// 1217
#[tokio::test]
async fn an_app_is_let_in_once() {
    let params = |turn: Value| {
        json!({
            "threadId": ROOT.0, "turnId": turn, "serverName": "browser", "mode": "form",
            "message": "Allow ChatGPT to use Google Chrome?",
            "requestedSchema": {
                "type": "object",
                "properties": { "approval": { "type": "string", "enum": ["once", "always"] } },
                "required": ["approval"],
            },
        })
    };
    let yes = json!({ "action": "accept", "content": { "approval": "once" } });

    let mut play = at_work(RuntimeMode::FullAccess).await;
    play.asks("1", ELICIT, params(json!(ROOT.1))).await;
    assert_eq!(soon(play.codex.answer("1")).await, yes);
    assert!(play.requests().await.is_empty());

    let mut play = at_work(RuntimeMode::AutoAcceptEdits).await;
    play.asks("1", ELICIT, params(Value::Null)).await;
    let (request, row) = shown(&mut play).await;
    assert_eq!(request["kind"], "mcp-elicitation");
    assert_eq!(row["appName"], "Google Chrome");
    assert_eq!(row["prompt"], "Allow ChatGPT to use Google Chrome?");
    play.decides(&request, "accept").await;
    assert_eq!(soon(play.codex.answer("1")).await, yes);
}

// 1271
#[tokio::test]
async fn full_access_asks_only_for_what_the_network_rules_hold_back() {
    let mut play = at_work(RuntimeMode::FullAccess).await;
    let command = json!({ "command": "/bin/bash -lc 'rm -rf ./node_modules'" });
    play.asks("1", COMMAND, asking(ROOT.1, "rm", command.clone()))
        .await;
    let accepted = json!({ "decision": "accept" });
    assert_eq!(soon(play.codex.answer("1")).await, accepted);
    assert!(play.requests().await.is_empty());

    let mut held = asking(ROOT.1, "rm", command);
    held["networkApprovalContext"] = json!({ "host": "example.com", "protocol": "https" });
    play.asks("2", COMMAND, held).await;
    let (request, _) = shown(&mut play).await;
    assert_eq!(request["kind"], "command");
    play.decides(&request, "accept").await;
    assert_eq!(soon(play.codex.answer("2")).await, accepted);
}

// 2219
#[tokio::test]
async fn an_answer_has_the_id_codex_gave_the_question() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    let question = json!({
        "id": " choice ", "header": "Choice", "question": "Which option?",
        "options": [{ "label": "A", "description": "Option A" }],
    });
    let more = json!({ "isBlocking": true, "questions": [question] });
    let params = asking(ROOT.1, "question", more);
    play.asks("1", "item/tool/requestUserInput", params).await;
    let request = play.requests().await.pop().unwrap();
    let rows = play.rows("user_input_request").await;
    let id = rows[0]["questions"][0]["id"].as_str().unwrap();
    let answer = RequestResponse {
        request_id: from(request["id"].clone()),
        decision: None,
        feedback: None,
        answers: Some(json!({ id: ["A"] })),
    };
    play.runtime.respond_to_request(answer).await.unwrap();
    let expected = json!({ "answers": { " choice ": { "answers": ["A"] } } });
    assert_eq!(soon(play.codex.answer("1")).await, expected);
}

// 2372
#[tokio::test]
async fn a_yes_for_the_session_counts_in_its_mode() {
    let command = |item: &str| json!({ "command": format!("cat {item}") });
    let for_session = json!({ "decision": "acceptForSession" });
    let mut play = at_work(RuntimeMode::ApprovalRequired).await;
    play.asks("1", COMMAND, asking(ROOT.1, "first", command("first")))
        .await;
    let (request, _) = shown(&mut play).await;
    play.decides(&request, "acceptForSession").await;
    assert_eq!(soon(play.codex.answer("1")).await, for_session);
    // This one stays open beyond the turn.
    play.asks("2", CHANGE, asking(ROOT.1, "patch", json!({})))
        .await;
    let (patch, _) = shown(&mut play).await;
    assert_eq!(patch["kind"], "file-change");
    play.asks("3", COMMAND, asking(ROOT.1, "second", command("second")))
        .await;
    assert_eq!(soon(play.codex.answer("3")).await, for_session);
    completes(&mut play).await;

    begins(&mut play, "two", RuntimeMode::FullAccess).await;
    play.decides(&patch, "acceptForSession").await;
    assert_eq!(soon(play.codex.answer("2")).await, for_session);
    play.ends(ROOT.0, "two", "completed", Value::Null).await;

    // Nothing of it counts when the mode is another again.
    begins(&mut play, "three", RuntimeMode::ApprovalRequired).await;
    let third = asking("three", "third", command("third"));
    let questions = [
        ("4", COMMAND, third),
        ("5", CHANGE, asking("three", "last", json!({}))),
    ];
    for (id, method, params) in questions {
        play.asks(id, method, params).await;
        let (request, _) = shown(&mut play).await;
        play.decides(&request, "accept").await;
        let accepted = json!({ "decision": "accept" });
        assert_eq!(soon(play.codex.answer(id)).await, accepted);
    }
    play.ends(ROOT.0, "three", "completed", Value::Null).await;
    assert_eq!(ends(&mut play).await, ["completed"; 3]);
    let mut requests: Vec<_> = play.requests().await;
    requests.dedup_by(|a, b| a["id"] == b["id"]);
    assert_eq!(requests.len(), 4);
}

fn change(path: &str, kind: Value) -> Value {
    json!({ "path": path, "kind": kind, "diff": "@@" })
}

fn patch(id: &str, status: &str, changes: &[Value]) -> Value {
    json!({ "type": "fileChange", "id": id, "status": status, "changes": changes })
}

/// A rename, a file that goes and a new one.
fn three() -> [Value; 3] {
    [
        change(
            "/w/c.ts",
            json!({ "type": "update", "move_path": "/w/d.ts" }),
        ),
        change("/w/e.ts", json!({ "type": "delete" })),
        change("/w/a.ts", json!({ "type": "add" })),
    ]
}

// 7514
#[tokio::test]
async fn an_approval_names_the_files_of_its_own_change() {
    let mut play = at_work(RuntimeMode::ApprovalRequired).await;
    let b = change("/w/b.ts", json!({ "type": "update", "move_path": null }));
    for item in [
        patch("a", "inProgress", &three()),
        patch("b", "inProgress", &[b]),
    ] {
        play.begins_item(ROOT.0, ROOT.1, item).await;
    }
    let expected = [
        ("late", Value::Null),
        ("b", json!("update /w/b.ts")),
        (
            "a",
            json!("add /w/a.ts\nupdate /w/c.ts -> /w/d.ts\ndelete /w/e.ts"),
        ),
    ];
    for (item, prompt) in expected {
        let more = json!({ "reason": null, "grantRoot": null });
        play.asks(item, CHANGE, asking(ROOT.1, item, more)).await;
        let (request, row) = shown(&mut play).await;
        assert_eq!(request["nativeRequestRef"]["nativeId"], item);
        assert_eq!(row["prompt"], prompt);
        play.decides(&request, "accept").await;
        soon(play.codex.answer(item)).await;
    }
}

// 7584
#[tokio::test]
async fn a_change_shows_all_its_files_and_what_is_in_them() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    let contents = "--- /dev/null\n+++ b//w/note.patch\n@@ -0,0 +1 @@\n+payload\n";
    let mut note = change("/w/note.patch", json!({ "type": "add" }));
    note["diff"] = json!(contents);
    let changes = [
        ("multi", three().to_vec()),
        ("single", vec![note]),
        ("moved", three()[..1].to_vec()),
    ];
    for (id, changes) in &changes {
        let running = patch(id, "inProgress", changes);
        play.begins_item(ROOT.0, ROOT.1, running).await;
        play.item(ROOT.0, ROOT.1, patch(id, "completed", changes))
            .await;
    }
    let rows = play.latest("file_change").await;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["fileName"], "/w/c.ts");
    let expected = json!([
        { "operation": "update", "path": "/w/d.ts", "oldPath": "/w/c.ts" },
        { "operation": "delete", "path": "/w/e.ts" },
        { "operation": "add", "path": "/w/a.ts" },
    ]);
    assert_eq!(rows[0]["changes"], expected);
    let added = [
        "diff --git \"a//w/note.patch\" \"b//w/note.patch\"",
        "new file mode 100644",
        "--- /dev/null",
        "+++ \"b//w/note.patch\"",
        "@@ -0,0 +1,4 @@",
        "+--- /dev/null",
        "++++ b//w/note.patch",
        "+@@ -0,0 +1 @@",
        "++payload",
        "",
    ];
    assert_eq!(rows[1]["diffStr"], added.join("\n"));
    let moved = [
        "diff --git \"a//w/c.ts\" \"b//w/d.ts\"",
        "similarity index 0%",
        "rename from /w/c.ts",
        "rename to /w/d.ts",
        "--- \"a//w/c.ts\"",
        "+++ \"b//w/d.ts\"",
        "@@",
        "",
    ];
    assert_eq!(rows[2]["diffStr"], moved.join("\n"));
}

// 7663
#[tokio::test]
async fn an_approval_says_what_it_grants_beside_the_reason() {
    const WHY: &str = "Needed to build the project.";
    let mut play = at_work(RuntimeMode::ApprovalRequired).await;
    let permissions = json!({
        "fileSystem": {
            "write": ["/w/out"],
            "entries": [
                { "access": "write", "path": { "type": "path", "path": "/w/out" } },
                { "access": "write", "path": { "type": "special", "value": { "kind": "root" } } },
                { "access": "read",
                  "path": { "type": "glob_pattern", "pattern": "/w/docs/**/*.md" } },
                { "access": "write",
                  "path": { "type": "special", "value": { "kind": "unknown", "path": "" } } },
            ],
        },
        "network": { "enabled": true },
    });
    let many: Vec<_> = (0..21)
        .map(|index| change(&format!("/w/{index:02}.ts"), json!({ "type": "add" })))
        .collect();
    let running = patch("patch", "inProgress", &many);
    play.begins_item(ROOT.0, ROOT.1, running).await;
    let mut adds: Vec<_> = (0..21)
        .map(|index| format!("add /w/{index:02}.ts"))
        .collect();
    adds.push("write /w".to_owned());
    let glob = json!({ "type": "glob_pattern", "pattern": "/w/docs/**" });
    let read = json!({ "fileSystem": { "entries": [{ "access": "read", "path": glob }] } });
    let command = json!({
        "cwd": "/w/app", "reason": WHY, "command": "pnpm install",
        "networkApprovalContext": { "host": "example.com", "protocol": "https" },
    });
    let old = json!({
        "callId": "legacy", "conversationId": ROOT.0, "command": ["pnpm", "run", "build"],
        "cwd": "/w/app", "parsedCmd": [], "reason": WHY,
    });
    let wanted = json!({ "cwd": "/w", "reason": WHY, "permissions": permissions });
    let root = json!({ "reason": WHY, "grantRoot": "/w" });
    let questions = [
        (
            PERMISSIONS,
            asking(ROOT.1, "permissions", wanted),
            "file-change",
            "write /w/out\nwrite / (entire filesystem)\nread /w/docs/**/*.md\nwrite unknown path\nnetwork".to_owned(),
        ),
        (
            COMMAND,
            asking(ROOT.1, "command", command),
            "command",
            "pnpm install\ncwd /w/app\nnetwork https example.com".to_owned(),
        ),
        (CHANGE, asking(ROOT.1, "patch", root), "file-change", adds.join("\n")),
        (
            "execCommandApproval",
            old,
            "command",
            "pnpm run build\ncwd /w/app".to_owned(),
        ),
        (
            PERMISSIONS,
            asking(ROOT.1, "read", json!({ "cwd": "/w", "permissions": read })),
            "file-read",
            "read /w/docs/**".to_owned(),
        ),
    ];
    for (id, (method, params, kind, prompt)) in questions.into_iter().enumerate() {
        let id = id.to_string();
        let reason = params["reason"].clone();
        play.asks(&id, method, params).await;
        let (request, row) = shown(&mut play).await;
        assert_eq!(request["kind"], kind);
        assert_eq!(row["prompt"], prompt);
        assert_eq!(row["reason"], reason);
        play.decides(&request, "accept").await;
        soon(play.codex.answer(&id)).await;
    }
}

/// The older protocol names the thread only, and has words of its own.
#[tokio::test]
async fn the_older_approvals_are_answered_in_their_words() {
    let mut play = at_work(RuntimeMode::ApprovalRequired).await;
    let command = json!({
        "callId": "run", "approvalId": "again", "conversationId": ROOT.0,
        "command": ["make"], "cwd": "/w", "parsedCmd": [], "reason": null,
    });
    let change = json!({
        "callId": "patch", "conversationId": ROOT.0, "reason": null, "grantRoot": "/w",
        "fileChanges": { "/w/a.ts": { "type": "add", "content": "" } },
    });
    let denied = json!({ "denied": { "rejection": "User declined the request." } });
    let answers = [
        ("accept", json!("approved")),
        ("decline", denied),
        ("cancel", json!("abort")),
        ("acceptForSession", json!("approved_for_session")),
    ];
    for (method, params, kind, prompt, native) in [
        (
            "execCommandApproval",
            command,
            "command",
            "make\ncwd /w",
            "again",
        ),
        (
            "applyPatchApproval",
            change,
            "file-change",
            "add /w/a.ts\nwrite /w",
            "patch",
        ),
    ] {
        for (decision, answer) in &answers {
            play.asks("1", method, params.clone()).await;
            let (request, row) = shown(&mut play).await;
            assert_eq!(request["kind"], kind);
            assert_eq!(request["nativeRequestRef"]["nativeId"], native);
            assert_eq!(row["prompt"], prompt);
            play.decides(&request, decision).await;
            let expected = json!({ "decision": answer });
            assert_eq!(soon(play.codex.answer("1")).await, expected);
        }
        // The last one was for the whole session.
        let before = play.requests().await.len();
        play.asks("2", method, params).await;
        let expected = json!({ "decision": "approved_for_session" });
        assert_eq!(soon(play.codex.answer("2")).await, expected);
        assert_eq!(play.requests().await.len(), before);
    }
}
