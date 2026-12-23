//! What the settings and the servers of a thread change.

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_kernel::{Cause, SettingsReader, SettingsWriter, cause};
use talia_model::RuntimeMode;
use talia_provider::McpTools;

use super::threads::{mcp_session, starts_a_thread};
use super::{ROOT, completes};
use crate::codex::{ensure, from, native};
use crate::play::{Play, settle, soon};

/// Settings a test can change. `None`: their file cannot be written.
struct Settings(Mutex<Option<Vec<Value>>>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        let approvals = self.0.lock().unwrap().clone().unwrap_or_default();
        Arc::new(from(json!({ "codexMcpToolApprovals": approvals })))
    }
}

#[async_trait]
impl SettingsWriter for Settings {
    async fn update(&self, patch: Value) -> Result<Arc<ServerSettings>, Cause> {
        let approval = patch["rememberCodexMcpToolApproval"].clone();
        let mut approvals = self.0.lock().unwrap();
        let kept = approvals.as_mut();
        kept.ok_or_else(|| cause(std::io::Error::other("read-only")))?
            .push(approval);
        drop(approvals);
        Ok(self.current())
    }
}

/// The model wants to use one of the app's own tools. The last state of the
/// question, when a person was asked.
async fn uses(play: &mut Play, turn: &str, tool: &str) -> Option<Value> {
    let mut input = play.input(turn);
    input.runtime_policy.runtime_mode = RuntimeMode::ApprovalRequired;
    play.start_with(input, turn).await;
    let before = play.requests().await.len();
    let params = json!({
        "threadId": ROOT.0, "turnId": turn, "serverName": "t3-code-direct", "mode": "form",
        "message": format!("Allow the t3-code-direct MCP server to run tool \"{tool}\"?"),
        "_meta": {
            "codex_approval_kind": "mcp_tool_call", "tool_name": tool,
            "persist": ["session", "always"],
        },
        "requestedSchema": { "type": "object", "properties": {} },
    });
    play.asks(turn, "mcpServer/elicitation/request", params)
        .await;
    let mut asked = play.requests().await;
    (asked.len() > before).then(|| asked.pop().unwrap())
}

async fn hears(play: &mut Play, turn: &str, action: &str) {
    assert_eq!(soon(play.codex.answer(turn)).await["action"], action);
    play.ends(ROOT.0, turn, "completed", Value::Null).await;
}

// 1105
#[tokio::test]
async fn a_tool_of_the_app_is_remembered_for_the_project() {
    let settings = Arc::new(Settings(Mutex::new(Some(Vec::new()))));
    let play = |settings: Arc<Settings>| {
        Play::with(Path::new("/nowhere"), move |host| {
            host.mcp.set(mcp_session(McpTools::default()));
            host.settings = Some(settings.clone());
            host.settings_writer = Some(settings);
        })
    };
    let mut first = play(Arc::clone(&settings)).await;
    let asked = uses(&mut first, "a", "delegate_task").await.unwrap();
    let rows = first.latest("approval_request").await;
    let options = rows[0]["options"].as_array().unwrap().iter();
    let mut always = options.filter(|option| option["decision"] == "acceptAlways");
    let expected = json!({
        "decision": "acceptAlways", "label": "Always allow in this project",
        "scope": "project",
    });
    assert_eq!(always.next(), Some(&expected));
    first.decides(&asked, "acceptAlways").await;
    hears(&mut first, "a", "accept").await;
    let saved = json!({
        "projectId": "project", "instanceId": "codex", "server": "t3-code-direct",
        "tool": "delegate_task",
    });
    assert_eq!(*settings.0.lock().unwrap(), Some(vec![saved]));

    let mut second = play(Arc::clone(&settings)).await;
    assert_eq!(uses(&mut second, "b", "delegate_task").await, None);
    hears(&mut second, "b", "accept").await;
    let asked = uses(&mut second, "c", "t3_thread_wait").await.unwrap();
    second.decides(&asked, "cancel").await;
    hears(&mut second, "c", "cancel").await;
    *settings.0.lock().unwrap() = Some(Vec::new());
    let asked = uses(&mut second, "d", "delegate_task").await.unwrap();
    second.decides(&asked, "accept").await;
    hears(&mut second, "d", "accept").await;
    assert_eq!(*settings.0.lock().unwrap(), Some(Vec::new()));

    // The call goes on although nothing can be kept.
    let mut third = play(Arc::new(Settings(Mutex::new(None)))).await;
    let asked = uses(&mut third, "e", "delegate_task").await.unwrap();
    third.decides(&asked, "acceptAlways").await;
    hears(&mut third, "e", "accept").await;
    let notices = third.latest("system_notice").await;
    let text = notices[0]["message"].as_str().unwrap();
    assert!(text.contains("delegate_task"), "{text}");
}

// 1312
#[tokio::test]
async fn codex_hears_who_asked_for_a_turn() {
    // Who wrote it, where, the schedule and the thread it comes from.
    let cases = [
        ("user", "web", None, None, Some("user")),
        ("user", "web", Some("scheduled"), None, Some("automation")),
        ("agent", "mcp", Some("scheduled"), None, Some("automation")),
        ("agent", "mcp", None, None, Some("agent")),
        ("agent", "server", None, Some("sender"), Some("agent")),
        ("agent", "provider", None, None, None),
    ];
    for (by, source, schedule, sender, expected) in cases {
        let mut play = Play::new().await;
        let mut turn = play.input("Hello");
        turn.message.created_by = by.to_owned();
        turn.message.creation_source = source.to_owned();
        turn.message.scheduled_task_id = schedule.map(str::to_owned);
        turn.message.sender_thread_id = sender.map(|id| from(json!(id)));
        let runtime = Arc::clone(&play.runtime);
        let started = tokio::spawn(async move { runtime.start_turn(turn).await });
        let asked = play.begins(ROOT.1).await;
        soon(started).await.unwrap().unwrap();
        let trigger = asked.get("turnTrigger").and_then(Value::as_str);
        assert_eq!(trigger, expected, "{by} from {source}");
    }
}

// 2308
#[tokio::test]
async fn a_server_that_does_not_start_is_told_beside_the_chat() {
    for is_before in [true, false] {
        let mut servers = None;
        let mut play = Play::with(Path::new("/nowhere"), |host| {
            servers = Some(Arc::clone(&host.mcp));
        })
        .await;
        if !is_before {
            play.start("use example_mcp", ROOT.1).await;
        }
        let login = "The login_mcp MCP server is not logged in. Run `codex mcp login login_mcp`.";
        for (name, status, error) in [
            ("example_mcp", "starting", None),
            (
                "example_mcp",
                "failed",
                Some("MCP client for `example_mcp` failed to start"),
            ),
            ("login_mcp", "failed", Some(login)),
        ] {
            let params = json!({
                "threadId": ROOT.0, "name": name, "status": status, "error": error,
                "failureReason": null,
            });
            play.says("mcpServer/startupStatus/updated", params).await;
        }
        if is_before {
            play.start("use example_mcp", ROOT.1).await;
        }
        completes(&mut play).await;
        assert!(play.rows("system_notice").await.is_empty());
        let failures = servers.unwrap().startup_failures();
        let failures = failures.borrow();
        let failures: Vec<_> = { failures.iter() }
            .map(|it| {
                (
                    it.failure.name.to_string(),
                    json!(it.failure)["signIn"].clone(),
                )
            })
            .collect();
        let sign_in = json!({ "threadId": "thread", "providerThreadId": play.thread.id });
        let expected = [
            ("example_mcp".to_owned(), Value::Null),
            ("login_mcp".to_owned(), sign_in),
        ];
        assert_eq!(failures, expected);
    }
}

struct Background;

impl SettingsReader for Background {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::new(from(json!({ "backgroundCompactionEnabled": true })))
    }
}

// 3149
#[tokio::test]
async fn codex_compacts_beside_a_turn_as_far_as_its_version_can() {
    let threshold = json!({ "enabled": true, "model_async_compact_threshold_percent": 85 });
    let limited = json!({ "model_auto_compact_token_limit": 200_000 });
    let cases = [
        ("T3 Code/0.177.0", Some(json!({})), threshold),
        ("T3 Code/0.163.0-alpha.1", Some(json!({})), json!(true)),
        ("T3 Code/0.177.0", Some(limited), json!(true)),
        // Nobody knows whether there is a limit.
        ("T3 Code/0.177.0", None, json!(true)),
    ];
    let mut play = Play::new().await;
    let config = starts_a_thread(&mut play, json!({})).await;
    assert_eq!(config.get("features.async_compaction"), None);
    for (agent, config, expected) in cases {
        let mut play = Play::with_codex(agent, |host| {
            host.settings = Some(Arc::new(Background));
        })
        .await;
        let config = match config {
            Some(config) => starts_a_thread(&mut play, config).await,
            None => {
                let runtime = Arc::clone(&play.runtime);
                let started = tokio::spawn(async move { runtime.ensure_thread(ensure()).await });
                play.codex
                    .refuses_with("config/read", -32001, "Server overloaded")
                    .await;
                let asked = play.codex.takes("thread/start", native()).await;
                soon(started).await.unwrap().unwrap();
                asked["config"].clone()
            }
        };
        assert_eq!(config["features.async_compaction"], expected, "{agent}");
        assert_eq!(config["suppress_unstable_features_warning"], true);
        settle().await;
    }
}

// 2142
#[tokio::test]
async fn a_question_codex_does_not_wait_for_stays_open_after_the_turn() {
    let mut play = Play::new().await;
    play.start("Continue while I decide.", ROOT.1).await;
    let item = json!({
        "type": "agentMessage", "id": "question", "text": "Which branch?", "delivery": "async",
        "questions": [{ "title": "Which branch?", "options": ["main", "dev"] }],
    });
    play.item(ROOT.0, ROOT.1, item).await;
    let usage = json!({
        "totalTokens": 15, "inputTokens": 10, "cachedInputTokens": 2, "outputTokens": 5,
        "reasoningOutputTokens": 1,
    });
    let usage = json!({ "total": usage, "last": usage, "modelContextWindow": 200_000 });
    let params = json!({ "threadId": ROOT.0, "turnId": ROOT.1, "tokenUsage": usage });
    play.says("thread/tokenUsage/updated", params).await;
    completes(&mut play).await;

    let requests = play.requests().await;
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["status"], "pending");
    assert_eq!(
        requests[0]["responseCapability"],
        json!({ "type": "message" })
    );
    let rows = play.latest("user_input_request").await;
    assert_eq!(rows[0]["responseMode"], "message");
    let options = rows[0]["questions"][0]["options"].as_array().unwrap();
    assert_eq!(super::each(options, "label"), ["main", "dev"]);
    let nodes = play.nodes().await;
    let node = nodes
        .iter()
        .find(|node| node["id"] == requests[0]["nodeId"]);
    assert_eq!(node.unwrap()["countsForRun"], false);
    assert!(play.messages().await.is_empty());

    let turns = play.turns().await;
    let mut used = turns.iter().map(|turn| &turn["tokenUsage"]);
    let used = used.find(|usage| !usage.is_null()).unwrap();
    assert_eq!(
        (&used["usedTokens"], &used["maxTokens"]),
        (&json!(15), &json!(200_000))
    );
    let done = turns
        .iter()
        .find(|turn| turn["status"] == "completed")
        .unwrap();
    let expected = json!({
        "usageStatus": "complete", "usageScope": "main_agent", "hasSubagents": false,
        "inputTokens": 10, "cachedInputTokens": 2, "outputTokens": 5, "reasoningTokens": 1,
    });
    assert_eq!(done["turnTokenUsage"], expected);
}
