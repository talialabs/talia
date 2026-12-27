//! Threads: how they are loaded and given other turns.

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_kernel::SettingsReader;
use talia_model::ProviderThread;
use talia_provider::{
    AdapterError, AdapterEvent, AppContext, ForkThread, McpSession, McpTools, RollbackTarget,
    RollbackThread, Secret, SessionRuntime,
};

use super::{ROOT, completes, ends};
use crate::codex::{ensure, from, native, policy, resume, selection};
use crate::play::{Play, settle, soon};

/// Does something with the session, and gives what came of it.
pub(super) fn does<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
    play: &Play,
    what: impl FnOnce(Arc<dyn SessionRuntime>, ProviderThread) -> F,
) -> tokio::task::JoinHandle<T> {
    tokio::spawn(what(Arc::clone(&play.runtime), play.thread.clone()))
}

pub(super) fn refused(message: &str) -> Result<Value, Value> {
    Err(json!({ "code": -32600, "message": message }))
}

pub(super) fn asked<'a>(served: &'a [(String, Value)], method: &str) -> Vec<&'a Value> {
    let asked = served.iter().filter(|(it, _)| it == method);
    asked.map(|(_, params)| params).collect()
}

pub(super) type Served = Vec<(String, Value)>;

pub(super) async fn resumes(
    play: &mut Play,
    answer: impl FnMut(&str, &Value) -> Result<Value, Value>,
) -> (Result<ProviderThread, AdapterError>, Served) {
    let resumed = does(play, |runtime, thread| async move {
        runtime.resume_thread(resume(&thread)).await
    });
    let served = play.codex.serves(answer).await;
    (soon(resumed).await.unwrap(), served)
}

pub(super) fn causes(error: &dyn std::error::Error) -> String {
    let causes = std::iter::successors(Some(error), |error| error.source());
    causes.map(|it| format!("{it}\n")).collect()
}

// 764
#[tokio::test]
async fn a_session_that_rests_fails_when_codex_exits() {
    let mut play = Play::new().await;
    play.start("go", ROOT.1).await;
    completes(&mut play).await;
    play.codex.exits();
    assert!(play.is_lost().await);
}

// 861
#[tokio::test]
async fn an_app_server_that_starts_no_thread_is_given_up() {
    let mut play = Play::new().await;
    let started = does(&play, |runtime, _| async move {
        runtime.ensure_thread(ensure()).await
    });
    soon(play.codex.asked("thread/start")).await;
    settle().await;
    play.passes(5 * 60_000).await;
    let error = causes(&soon(started).await.unwrap().unwrap_err());
    assert!(error.contains("did not answer thread/start"), "{error}");
    assert!(play.is_lost().await);
    let error = causes(&play.runtime.ensure_thread(ensure()).await.unwrap_err());
    assert!(error.contains("accepts no new work"), "{error}");
}

// 900
#[tokio::test]
async fn a_turn_codex_does_not_answer_for_fails() {
    for method in ["config/read", "turn/start"] {
        let mut play = Play::new().await;
        let turn = play.input("Hello");
        let started = does(
            &play,
            |runtime, _| async move { runtime.start_turn(turn).await },
        );
        if method == "config/read" {
            // The title comes first.
            let title = soon(play.codex.request()).await;
            assert_eq!(title["method"], "thread/name/set");
            let answer = json!({ "id": title["id"], "result": {} });
            play.codex.say(answer).await;
        }
        loop {
            let asked = soon(play.codex.request()).await;
            if asked["method"] == method {
                break;
            }
            let answer = json!({ "id": asked["id"], "result": { "config": {} } });
            play.codex.say(answer).await;
        }
        settle().await;
        play.passes(5 * 60_000).await;
        let error = causes(&soon(started).await.unwrap().unwrap_err());
        assert!(
            error.contains(&format!("did not answer {method}")),
            "{error}"
        );
        assert!(play.is_lost().await);
    }
}

// 940
#[tokio::test]
async fn a_turn_has_the_model_the_thread_was_resumed_with() {
    let mut play = Play::new().await;
    let settings = json!({
        "model": "other", "effort": "medium", "serviceTier": null, "modelProvider": "openai",
        "cwd": "/", "approvalPolicy": "never", "approvalsReviewer": "user",
        "collaborationMode": { "mode": "default", "settings": { "model": "other" } },
        "sandboxPolicy": { "type": "dangerFullAccess" },
    });
    let updated = json!({ "threadId": ROOT.0, "threadSettings": settings });
    play.says("thread/settings/updated", updated).await;
    let mut answer = native();
    answer["model"] = json!("gpt");
    let (resumed, _) = resumes(&mut play, |_, _| Ok(answer.clone())).await;
    resumed.unwrap();
    play.start("Say hi.", ROOT.1).await;
    completes(&mut play).await;
    let turns = play.turns().await;
    let done = turns.iter().rfind(|turn| turn["status"] == "completed");
    assert_eq!(done.unwrap()["model"], "gpt");
}

pub fn mcp_session(tools: McpTools) -> McpSession {
    McpSession {
        thread_id: from(json!("thread")),
        instance_id: from(json!("codex")),
        credential_id: "credential".to_owned(),
        endpoint: "http://127.0.0.1:43123/mcp".to_owned(),
        authorization: Secret::new("Bearer secret-codex-token".to_owned()),
        capabilities: Default::default(),
        subagent: false,
        tools,
        project: None,
        missing_tools: Default::default(),
    }
}

/// Codex starts a thread with this config of the user. What it was told.
pub async fn starts_a_thread(play: &mut Play, config: Value) -> Value {
    let started = does(play, |runtime, _| async move {
        runtime.ensure_thread(ensure()).await
    });
    {
        play.codex
            .answers("config/read", json!({ "config": config }))
    }
    .await;
    let asked = play.codex.takes("thread/start", native()).await;
    soon(started).await.unwrap().unwrap();
    asked["config"].clone()
}

// 1755
#[tokio::test]
async fn a_thread_gets_the_servers_of_its_session() {
    let server = |name: &str, transport: Value| talia_provider::McpServer {
        name: name.to_owned(),
        transport: from(transport),
    };
    let stdio = |args: Value, env: Value| json!({ "type": "stdio", "command": "node", "args": args, "env": env });
    let http =
        |url: &str, headers: Value| json!({ "type": "http", "url": url, "headers": headers });
    let env = json!([
        { "name": "SOURCE", "value": "pilot", "sensitive": false },
        { "name": "T3CODE_THREAD_ID", "value": "stale", "sensitive": false },
    ]);
    let mut gmail = http("https://gmailmcp.googleapis.com/mcp/v1", json!([]));
    gmail["oauth"] = json!({
        "clientId": "client-id",
        "clientSecret": { "value": "client-secret", "sensitive": true },
    });
    let bearer = json!([{ "name": "Authorization", "value": "Bearer lin", "sensitive": true }]);
    let tools = McpTools {
        servers: vec![
            server("shared", stdio(json!(["shared.js"]), env)),
            server("managed", stdio(json!([]), json!([]))),
            server("switched", http("https://example.com/mcp", json!([]))),
            server("linear", http("https://mcp.linear.app/mcp", bearer)),
            server("gmail", gmail),
        ],
        disabled_skills: vec!["grill-me".to_owned()],
        disabled_agent_servers: ["absent", "dotted.name", "remote"]
            .map(str::to_owned)
            .to_vec(),
    };
    let mut play = Play::with(Path::new("/nowhere"), |host| {
        host.mcp.set(mcp_session(tools));
    })
    .await;
    let config = json!({ "mcp_servers": {
        "envprobe": { "command": "python3", "env": { "FOO": "bar" } },
        "shared": { "command": "node" },
        "switched": { "command": "node" },
        "remote": { "url": "https://example.com/mcp" },
        "dotted.name": { "command": "node" },
    } });
    let config = starts_a_thread(&mut play, config).await;
    let ours = json!({ "T3CODE_THREAD_ID": "thread", "T3CODE_MCP_SERVER": "1" });
    let mut shared = ours.clone();
    shared["SOURCE"] = json!("pilot");
    let own = "http://127.0.0.1:43123/mcp";
    let expected = [
        ("envprobe.env.T3CODE_THREAD_ID", json!("thread")),
        ("envprobe.env.T3CODE_MCP_SERVER", json!("1")),
        (
            "shared",
            json!({ "command": "node", "args": ["shared.js"], "env": shared }),
        ),
        (
            "managed",
            json!({ "command": "node", "args": [], "env": ours }),
        ),
        (
            "switched",
            json!({ "url": "https://example.com/mcp", "http_headers": {} }),
        ),
        ("remote.enabled", json!(false)),
        (
            "linear",
            json!({
                "url": "https://mcp.linear.app/mcp",
                "http_headers": { "Authorization": "Bearer lin" },
            }),
        ),
        (
            "gmail",
            json!({
                "url": "https://gmailmcp.googleapis.com/mcp/v1", "http_headers": {},
                "oauth": { "client_id": "client-id", "client_secret": "client-secret" },
            }),
        ),
        (
            "talia",
            json!({
                "url": own, "tool_timeout_sec": 3900,
                "http_headers": { "Authorization": "Bearer secret-codex-token" },
                "disabled_tools": ["thread_wait", "delegate_task"],
            }),
        ),
        (
            "talia-direct",
            json!({
                "url": own, "tool_timeout_sec": 3900,
                "http_headers": {
                    "Authorization": "Bearer secret-codex-token", "t3-direct-tools": "1",
                },
                "enabled_tools": ["thread_wait", "delegate_task"],
                "omit_tools_from": ["code_mode", "deferred"],
            }),
        ),
        ("absent.enabled", Value::Null),
        ("dotted.name.enabled", Value::Null),
    ];
    for (key, value) in expected {
        assert_eq!(config[format!("mcp_servers.{key}")], value, "{key}");
    }
    assert_eq!(config.get("mcp_servers"), None);
    let skills = json!({ "config": [{ "name": "grill-me", "enabled": false }] });
    assert_eq!(config["skills"], skills);
}

#[tokio::test]
async fn a_person_hears_once_that_codex_did_not_read_its_config() {
    let mut play = Play::with(Path::new("/nowhere"), |host| {
        host.mcp.set(mcp_session(McpTools::default()));
    })
    .await;
    let started = does(&play, |runtime, _| async move {
        runtime.ensure_thread(ensure()).await
    });
    play.codex
        .refuses_with("config/read", -32001, "Server overloaded")
        .await;
    let asked = {
        let unread = json!({ "thread": { "id": "unread", "createdAt": 1, "updatedAt": 1 } });
        play.codex.takes("thread/start", unread).await
    };
    play.thread = soon(started).await.unwrap().unwrap();
    // Codex joins these with what the person has under the same names.
    let servers = asked["config"].as_object().unwrap();
    assert!(servers.contains_key("mcp_servers.t3-code"));
    assert!(!servers.contains_key("mcp_servers.talia"));
    for turn in ["one", "two"] {
        play.start(turn, turn).await;
        play.ends("unread", turn, "completed", Value::Null).await;
    }
    let notices = play.latest("system_notice").await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    let text = notices[0]["message"].as_str().unwrap();
    assert!(text.contains("could not say"), "{text}");
}

// 2453
#[tokio::test]
async fn an_older_codex_gets_the_notes_back_that_it_drops_when_it_compacts() {
    for (agent, is_older) in [("T3 Code/0.156.1", true), ("T3 Code/0.171.0", false)] {
        let mut play = Play::with_codex(agent, |host| {
            host.mcp.set(mcp_session(McpTools::default()));
        })
        .await;
        let mut turn = play.input("work");
        turn.app_context = vec![AppContext {
            key: "note".to_owned(),
            text: "Written by a page".to_owned(),
            updated_at: None,
        }];
        let started = does(
            &play,
            |runtime, _| async move { runtime.start_turn(turn).await },
        );
        let sent = play.begins(ROOT.1).await;
        soon(started).await.unwrap().unwrap();
        let sent = sent["additionalContext"].as_object().unwrap();
        assert!(sent.len() > 1, "{sent:?}");
        let item = json!({ "type": "contextCompaction", "id": "compact" });
        play.item(ROOT.0, ROOT.1, item).await;
        assert!(play.codex.serves(|_, _| Ok(json!({}))).await.is_empty());
        completes(&mut play).await;
        let served = play.codex.serves(|_, _| Ok(json!({}))).await;
        let given = asked(&served, "thread/inject_items");
        assert_eq!(given.len(), usize::from(is_older));
        for given in given {
            assert_eq!(given["threadId"], ROOT.0);
            let items = sent.iter().map(|(key, note)| {
                let text = note["value"].as_str().unwrap();
                let (role, tag) = match note["kind"] == "untrusted" {
                    true => ("user", format!("external_{key}")),
                    false => ("developer", key.clone()),
                };
                let text = format!("<{tag}>{text}</{tag}>");
                let content = json!([{ "type": "input_text", "text": text }]);
                json!({ "type": "message", "role": role, "content": content })
            });
            assert_eq!(given["items"], json!(items.collect::<Vec<_>>()));
        }
        // Only a compaction makes Codex forget them.
        play.start("next", "next").await;
        play.ends(ROOT.0, "next", "completed", Value::Null).await;
        assert!(play.codex.serves(|_, _| Ok(json!({}))).await.is_empty());
    }
}

// 3260
#[tokio::test]
async fn a_resume_asks_for_no_history_and_says_whom_it_is_for() {
    let mut play = Play::new().await;
    let before = play.seen().await.len();
    let answer = json!({ "thread": { "id": ROOT.0, "updatedAt": 1_782_622_450 } });
    let threads = [Some("thread"), None, Some("explicit")];
    for thread in threads {
        let resumed = does(&play, |runtime, mut known| async move {
            known.app_thread_id = None;
            let mut input = resume(&known);
            input.thread_id = thread.map(|id| from(json!(id)));
            runtime.resume_thread(input).await
        });
        let asked = play.codex.takes("thread/resume", answer.clone()).await;
        let resumed = soon(resumed).await.unwrap().unwrap();
        let resumed = serde_json::to_value(resumed).unwrap();
        assert_eq!(resumed["nativeThreadRef"]["nativeId"], ROOT.0);
        assert_eq!(resumed["status"], "idle");
        assert_eq!(resumed["updatedAt"], "2026-06-28T04:54:10.000Z");
        assert_eq!(asked["excludeTurns"], true);
        let env = &asked["config"]["shell_environment_policy.set.T3CODE_THREAD_ID"];
        assert_eq!(*env, json!(thread));
    }
    let seen = &play.seen().await[before..];
    let phases: Vec<_> = { seen.iter() }
        .filter_map(|event| match event {
            AdapterEvent::SessionUpdated(session) => serde_json::to_value(&**session).ok(),
            _ => None,
        })
        .map(|it| {
            (
                it["startupPhase"].clone(),
                it["startupPhaseThreadId"].clone(),
            )
        })
        .collect();
    let nothing = (Value::Null, Value::Null);
    let expected = [
        (json!("resume"), json!("thread")),
        nothing.clone(),
        (json!("resume"), json!("explicit")),
        nothing,
    ];
    assert_eq!(phases, expected);
}

/// A turn of the thread as this server keeps it.
pub(super) fn record(play: &Play, id: &str, ordinal: u32, native: Option<&str>) -> Value {
    let native =
        native.map(|id| json!({ "driver": "codex", "nativeId": id, "strength": "strong" }));
    json!({
        "id": id, "providerThreadId": play.thread.id, "nodeId": "node", "runAttemptId": null,
        "ordinal": ordinal, "status": "completed", "nativeTurnRef": native,
        "startedAt": null, "completedAt": null,
    })
}

pub(super) fn fork(play: &Play, turn: &Value) -> ForkThread {
    ForkThread {
        source: play.thread.clone(),
        source_turns: vec![from(turn.clone())],
        turn: Some(from(turn["id"].clone())),
        message: None,
        target_thread: from(json!("fork")),
        owner_node: None,
        model_selection: Some(selection()),
        runtime_policy: Some(policy()),
    }
}

pub(super) fn copy() -> Value {
    json!({ "thread": { "id": "copy", "createdAt": 1, "updatedAt": 1 } })
}

// 3321
#[tokio::test]
async fn a_thread_is_loaded_with_the_effort_it_is_to_have() {
    let mut play = Play::new().await;
    let high = json!({
        "instanceId": "codex", "model": "gpt",
        "options": [{ "id": "reasoningEffort", "value": "high" }],
    });
    let mut input = resume(&play.thread);
    input.model_selection = Some(from(high.clone()));
    let resumed = does(&play, |runtime, _| async move {
        runtime.resume_thread(input).await
    });
    let asked = play.codex.takes("thread/resume", native()).await;
    soon(resumed).await.unwrap().unwrap();
    assert_eq!(asked["config"]["model_reasoning_effort"], "high");
    let mut input = fork(&play, &record(&play, "first", 1, Some("first")));
    input.model_selection = Some(from(high));
    let forked = does(&play, |runtime, _| async move {
        runtime.fork_thread(input).await
    });
    let asked = play.codex.takes("thread/fork", copy()).await;
    soon(forked).await.unwrap().unwrap();
    assert_eq!(asked["config"]["model_reasoning_effort"], "high");
}

// 3698
#[tokio::test]
async fn a_thread_another_client_writes_to_is_in_use() {
    let mut play = Play::new().await;
    let (resumed, _) = resumes(&mut play, |_, _| {
        refused("thread native already has an active writer")
    })
    .await;
    let error = resumed.unwrap_err();
    assert!(
        matches!(error, AdapterError::ThreadInUse { .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("open in another Codex client"));
}

// 6604
#[tokio::test]
async fn an_archived_thread_is_taken_out_for_an_undo_and_for_a_copy() {
    let mut play = Play::new().await;
    let records = [
        record(&play, "first", 1, Some("first")),
        record(&play, "second", 2, Some("second")),
    ];
    let input = RollbackThread {
        provider_thread: play.thread.clone(),
        target: RollbackTarget::Turn {
            checkpoint: from(json!("checkpoint")),
            run_ordinal: 1,
            turn: Box::new(from(records[0].clone())),
            message: None,
        },
        turns: records.clone().map(from).to_vec(),
    };
    let undo = does(&play, |runtime, _| async move {
        runtime.rollback_thread(input).await
    });
    let mut refusals = 0;
    let mut answer = |method: &str, _: &Value| match method {
        "thread/read" => Ok(json!({ "thread": {
            "id": ROOT.0, "historyMode": "paginated", "status": { "type": "notLoaded" },
            "cwd": "/archived-project",
        } })),
        "thread/resume" | "thread/fork" if refusals % 2 == 0 => {
            refusals += 1;
            refused("session native is archived")
        }
        "thread/fork" => Ok(copy()),
        "thread/resume" => {
            refusals += 1;
            Ok(native())
        }
        "thread/turns/list" => {
            Ok(json!({ "data": [{ "id": "second" }, { "id": "first" }], "nextCursor": null }))
        }
        _ => Ok(native()),
    };
    let mut served = play.codex.serves(&mut answer).await;
    let snapshot = soon(undo).await.unwrap().unwrap();
    let head = json!(snapshot.provider_thread.native_conversation_head_ref);
    assert_eq!(head["nativeId"], "first");
    let reads = asked(&served, "config/read");
    let expected = json!({ "cwd": "/archived-project", "includeLayers": false });
    assert_eq!(*reads.last().unwrap(), &expected);

    let input = fork(&play, &records[0]);
    let forked = does(&play, |runtime, _| async move {
        runtime.fork_thread(input).await
    });
    served.extend(play.codex.serves(&mut answer).await);
    let forked = json!(soon(forked).await.unwrap().unwrap());
    assert_eq!(forked["forkedFrom"]["providerTurnId"], "first");
    assert_eq!(asked(&served, "thread/unarchive").len(), 2);
}

// 6681
#[tokio::test]
async fn an_undo_that_is_repeated_forgets_no_more() {
    let known = |play: &Play, turns: &[(&str, u32, Option<&str>)]| -> Vec<Value> {
        let turns = turns.iter();
        turns
            .map(|(id, ordinal, native)| record(play, id, *ordinal, *native))
            .collect()
    };
    let cases = [
        (
            &["imported", "first"][..],
            &[("first", 1, Some("first"))][..],
            None,
            ["imported"],
        ),
        (
            &["kept", "later", "latest"],
            &[
                ("latest", 4, Some("latest")),
                ("kept", 1, Some("kept")),
                ("control", 2, None),
                ("later", 3, Some("later")),
            ],
            Some(2),
            ["kept"],
        ),
    ];
    for (native_turns, turns, target, expected) in cases {
        let mut play = Play::new().await;
        let turns = known(&play, turns);
        let checkpoint = from(json!("checkpoint"));
        let target = match target {
            None => RollbackTarget::ThreadStart { checkpoint },
            Some(index) => {
                let mut turn: Value = turns[index].clone();
                // The ordinal of the caller's record is not the one that counts.
                turn["ordinal"] = json!(4);
                RollbackTarget::Turn {
                    checkpoint,
                    run_ordinal: 2,
                    turn: Box::new(from(turn)),
                    message: None,
                }
            }
        };
        let input = RollbackThread {
            provider_thread: play.thread.clone(),
            target,
            turns: turns.into_iter().map(from).collect(),
        };
        let mut left: Vec<&str> = native_turns.to_vec();
        for _ in 0..2 {
            let input = input.clone();
            let undo = does(&play, |runtime, _| async move {
                runtime.rollback_thread(input).await
            });
            let serves = play.codex.serves(|method, params| {
                Ok(match method {
                    "thread/read" => json!({ "thread": {
                        "id": ROOT.0, "historyMode": "paginated", "status": { "type": "idle" },
                    } }),
                    "thread/turns/list" => {
                        let turns = left.iter().rev().map(|id| json!({ "id": id }));
                        json!({ "data": turns.collect::<Vec<_>>(), "nextCursor": null })
                    }
                    "thread/revert" => {
                        let before = params["beforeTurnId"].as_str().unwrap();
                        let at = left.iter().position(|id| *id == before).unwrap();
                        left.truncate(at);
                        native()
                    }
                    _ => native(),
                })
            });
            serves.await;
            soon(undo).await.unwrap().unwrap();
            assert_eq!(left, expected);
        }
    }
}

struct Settings(Mutex<bool>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        let background = *self.0.lock().unwrap();
        Arc::new(from(json!({ "backgroundCompactionEnabled": background })))
    }
}

/// Codex keeps the servers and the way of compacting that a thread was loaded
/// with.
#[tokio::test]
async fn a_thread_is_loaded_anew_when_a_server_is_gone_or_the_compaction_another() {
    let settings = Arc::new(Settings(Mutex::new(false)));
    let mut play = Play::with(Path::new("/nowhere"), |host| {
        host.settings = Some(settings.clone());
    })
    .await;
    let servers = |names: &[&str]| {
        let servers = names
            .iter()
            .map(|name| (*name, json!({ "command": "node" })));
        let servers: std::collections::BTreeMap<_, _> = servers.collect();
        json!({ "mcp_servers": servers })
    };
    starts_a_thread(&mut play, servers(&["one", "two"])).await;
    // The turn, the servers in the config by then, whether the user has the
    // compaction beside turns on, and whether the thread is loaded anew.
    let turns = [
        ("a", Some(&["one", "two", "three"][..]), false, false),
        ("b", Some(&["one", "three"]), false, true),
        ("c", Some(&["one", "three"]), false, false),
        ("d", Some(&["one", "three"]), true, true),
        ("e", None, false, false),
        ("f", Some(&["one", "three"]), true, false),
    ];
    for (id, names, background, is_anew) in turns {
        *settings.0.lock().unwrap() = background;
        let turn = play.input(id);
        let started = does(
            &play,
            |runtime, _| async move { runtime.start_turn(turn).await },
        );
        let mut methods = Vec::new();
        loop {
            let asked = soon(play.codex.request()).await;
            let method = asked["method"].as_str().unwrap().to_owned();
            let answer = match (method.as_str(), names) {
                ("config/read", Some(names)) => Ok(json!({ "config": servers(names) })),
                ("config/read", None) => refused("no config"),
                ("thread/unsubscribe", _) => Ok(json!({ "status": "unsubscribed" })),
                ("thread/resume", _) => {
                    let params = &asked["params"];
                    assert_eq!(params["excludeTurns"], true);
                    assert_eq!(params.get("model"), None);
                    assert_eq!(params.get("cwd"), None);
                    let compacts = params["config"].get("features.async_compaction");
                    assert_eq!(compacts.is_some(), background);
                    Ok(native())
                }
                ("turn/start", _) => {
                    let turn = json!({ "id": id, "status": "inProgress", "startedAt": 1 });
                    Ok(json!({ "turn": turn }))
                }
                _ => Ok(json!({})),
            };
            let answer = match answer {
                Ok(result) => json!({ "id": asked["id"], "result": result }),
                Err(error) => json!({ "id": asked["id"], "error": error }),
            };
            play.codex.say(answer).await;
            let is_last = method == "turn/start";
            methods.push(method);
            if is_last {
                break;
            }
        }
        soon(started).await.unwrap().unwrap();
        let usual = ["thread/name/set", "config/read", "thread/sample"];
        methods.retain(|method| !usual.contains(&method.as_str()));
        let expected = match is_anew {
            true => &["thread/unsubscribe", "thread/resume", "turn/start"][..],
            false => &["turn/start"],
        };
        assert_eq!(methods, expected, "{id}");
        play.ends(ROOT.0, id, "completed", Value::Null).await;
    }
    assert_eq!(ends(&mut play).await, ["completed"; 6]);
}
