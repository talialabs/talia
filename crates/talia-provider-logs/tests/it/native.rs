//! What goes through an agent's streams into the files, and what must not.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use serde_json::{Value, json};
use talia_provider::{NativeLog, NativeSink as _};
use talia_provider_logs::{Limits, Sink, Stream};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::support::{Logs, untimed};

async fn attached(logs: &Logs) -> (Sink, NativeLog) {
    let sink = Sink::default();
    sink.attach(logs.open(Limits::default()).await);
    let log = NativeLog::new(sink.session("agent", "session-1", "one"));
    (sink, log)
}

/// Writes `output` to the agent's side and reads it through the log.
async fn read_through(log: &NativeLog, protocol: &'static str, output: &str) {
    let held = std::io::Cursor::new(output.as_bytes().to_vec());
    let mut reader = log.reader(protocol, Box::new(held));
    let mut read = String::new();
    reader.read_to_string(&mut read).await.unwrap();
    assert_eq!(read, output);
}

fn payloads(content: &str) -> Vec<Value> {
    content
        .lines()
        .map(|line| {
            let (_, record) = line.split_once(" NTIVE: ").unwrap();
            serde_json::from_str::<Value>(record).unwrap()["event"].clone()
        })
        .collect()
}

#[tokio::test]
async fn lines_become_upstreams_records() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    let (agent, mut held) = tokio::io::duplex(4);
    let mut writer = log.writer("acp.json-rpc", Box::new(agent));
    let sent = tokio::spawn(async move {
        // In pieces, and more than the pipe holds.
        writer.write_all(b"{\"id\":1,\"meth").await.unwrap();
        writer.write_all(b"od\":\"initialize\"}\n").await.unwrap();
    });
    let mut through = String::new();
    held.read_to_string(&mut through).await.unwrap();
    sent.await.unwrap();
    assert_eq!(through, "{\"id\":1,\"method\":\"initialize\"}\n");

    let chunk = json!({"method": "session/update",
        "params": {"update": {"sessionUpdate": "agent_message_chunk"}}});
    let call = json!({"method": "session/update",
        "params": {"update": {"sessionUpdate": "tool_call"}}});
    let long = "a".repeat(5 * 1024 * 1024);
    let output = format!("{chunk}\n{call}\nnot JSON at all\n\n{long}\nno end");
    read_through(&log, "acp.json-rpc", &output).await;
    sink.store().unwrap().close().await;

    let content = fs::read_to_string(logs.file("one")).unwrap();
    assert!(content.contains(
        r#"NTIVE: {"provider":"agent","protocol":"acp.json-rpc","kind":"protocol","providerSessionId":"session-1","event":{"direction":"outgoing","stage":"decoded","payload":{"id":1,"method":"initialize"}}}"#
    ), "{content}");
    let events = payloads(&content);
    let read = |stage: &str, payload: Value| json!({"direction": "incoming", "stage": stage, "payload": payload});
    assert_eq!(
        events[1..],
        [
            read(
                "decoded",
                json!({"method": "session/update", "payload": {"update": {"sessionUpdate": "tool_call"}}})
            ),
            read("decode_failed", "not JSON at all".into()),
            read("decode_failed", json!({"omittedBytes": 5 * 1024 * 1024})),
            read("decode_failed", "no end".into()),
        ]
    );
}

#[tokio::test]
async fn codexs_frames_go_to_their_threads() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    let protocol = "codex.app-server";
    log.sent(protocol, &json!({"id": 1, "method": "initialize"}));
    log.sent(
        protocol,
        &json!({"id": 2, "method": "thread/start", "params": {"config": {
            "shell_environment_policy.set.T3CODE_THREAD_ID": "two",
            "shell_environment_policy.set.ACME": "quite-secret-value",
        }}}),
    );
    log.received(
        protocol,
        &json!({"id": 2, "result": {"thread": {"id": "n"}}}),
    );
    log.received(
        protocol,
        &json!({"method": "turn/started", "params": {"threadId": "n"}}),
    );
    log.received(
        protocol,
        &json!({"method": "item/agentMessage/delta", "params": {"threadId": "n"}}),
    );
    sink.store().unwrap().close().await;

    let files = untimed(logs.folder.path());
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        ["events._global.log", "events.two.log"]
    );
    let two = &files["events.two.log"];
    assert_eq!(two.lines().count(), 3, "{two}");
    assert!(two.contains(r#"T3CODE_THREAD_ID":"two""#), "{two}");
    assert!(!two.contains("quite-secret-value"), "{two}");
}

#[tokio::test]
async fn passing_updates_of_the_other_agents_are_left_out() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    log.received("muse.msp", &json!({"method": "item/delta"}));
    log.received(
        "pi.rpc",
        &json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta"}}),
    );
    log.received("pi.rpc", &json!({"type": "tool_execution_update"}));
    log.received(
        "opencode.http",
        &json!({"type": "message.part.delta", "payload": {}}),
    );
    log.received("pi.rpc", &json!({"type": "tool_execution_end"}));
    sink.store().unwrap().close().await;
    let content = fs::read_to_string(logs.file("one")).unwrap();
    assert_eq!(content.lines().count(), 1, "{content}");
}

/// A secret that is named once is taken out wherever it turns up again, also
/// when the record that named it was not kept.
#[tokio::test]
async fn a_named_secret_is_taken_out_where_nothing_names_it() {
    let logs = Logs::new();
    let (sink, log) = attached(&logs).await;
    sink.hide(&json!({"environment": [
        {"name": "PLAIN", "value": "s3cr3t-marked", "sensitive": true},
        {"name": "GIT_AUTHOR_NAME", "value": "kept-author"},
    ], "config": {"serverPassword": "s3cr3t-password"}}));
    log.sent(
        "acp.json-rpc",
        &json!({"params": {"mcpServers": [
            {"headers": [{"name": "Authorization", "value": "Bearer s3cr3t-bearer"}]},
            {"env": [{"name": "ACME_TOKEN", "value": "s3cr3t-\"quoted\""}]},
            {"headers": [{"name": "X-Team", "value": "s3cr3t-header"},
                {"name": "Accept", "value": "kept-accept"}]},
        ]}}),
    );
    // Not kept, and still heard.
    log.received(
        "claude-agent-sdk.query",
        &json!({"type": "stream_event", "event": {"type": "content_block_delta"},
            "api_key": "s3cr3t-dropped"}),
    );
    let variables = [("ACME_API_KEY", "s3cr3t-spawned"), ("HOME", "kept-home")];
    let variables = variables.map(|(name, value)| (name.into(), value.into()));
    let variables: std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString> =
        variables.into_iter().collect();
    log.environment(&variables);
    log.sent(
        "codex.app-server",
        &json!({"params": {"config": {"mcp_servers.x.http_headers.X-Team": "s3cr3t-dotted"}}}),
    );
    let printed = "s3cr3t-header s3cr3t-spawned s3cr3t-dotted kept-accept kept-home s3cr3t-marked s3cr3t-password s3cr3t-bearer s3cr3t-\"quoted\" \
        s3cr3t-dropped kept-author";
    log.received("acp.json-rpc", &json!({"output": printed, printed: 1}));
    let store = sink.store().unwrap();
    store.write(
        Stream::Orchestration,
        Some("one"),
        &json!({"text": printed}),
    );
    store.close().await;
    let content = fs::read_to_string(logs.file("one")).unwrap();
    assert!(!content.contains("s3cr3t"), "{content}");
    for kept in ["kept-author", "kept-accept", "kept-home"] {
        assert!(content.contains(kept), "{kept}: {content}");
    }
    for line in content.lines() {
        let (_, record) = line.split_once(": ").unwrap();
        serde_json::from_str::<Value>(record).unwrap();
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn the_files_are_the_owners_alone() {
    let logs = Logs::new();
    let folder = logs.folder.path();
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(logs.file("old"), "").unwrap();
    fs::set_permissions(logs.file("old"), fs::Permissions::from_mode(0o644)).unwrap();
    let limits = Limits {
        max_bytes: 100,
        ..Limits::default()
    };
    let store = logs.open(limits).await;
    for id in 0..4 {
        for thread in ["old", "new"] {
            store.write(Stream::Native, Some(thread), &json!({ "id": id }));
        }
    }
    store.close().await;
    assert_eq!(mode(folder), 0o700);
    let files: Vec<_> = fs::read_dir(folder).unwrap().collect();
    assert!(files.len() > 2, "nothing was rotated");
    for file in files {
        let path = file.unwrap().path();
        assert_eq!(mode(&path), 0o600, "{}", path.display());
    }
}

/// A disk that does not answer, as a pipe that nobody reads does: the writer
/// waits, and who records does not.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_disk_that_hangs_holds_up_nobody() {
    let logs = Logs::new();
    let pipe = logs.file("stuck");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let store = logs.open(Limits::default()).await;
    store.write(Stream::Native, Some("stuck"), &json!({ "id": 0 }));
    logs.clock.advance(std::time::Duration::from_secs(1)).await;
    // Each of these returns, though nothing is being written.
    for id in 0..5_000 {
        store.write(Stream::Native, Some("one"), &json!({ "id": id }));
    }
    assert!(!logs.file("one").exists());
    // The disk answers again.
    let reading = tokio::task::spawn_blocking(move || fs::read_to_string(pipe));
    store.close().await;
    assert!(reading.await.unwrap().unwrap().contains(r#"{"id":0}"#));
    let lines = fs::read_to_string(logs.file("one")).unwrap();
    // What the store holds while it waits; the rest was dropped.
    let held = lines.lines().count();
    assert!((1_023..=1_024).contains(&held), "{held}");
}
