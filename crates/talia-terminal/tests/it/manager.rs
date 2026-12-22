//! The cases of upstream's `Manager.*.test.ts` that apply here, against real
//! shells.

use std::sync::Arc;

use anyhow::Context as _;
use serde_json::{Value, json};
use talia_app::RpcError;
use talia_terminal::{
    AttachRequest, CloseRequest, Cursor, ObserveRequest, TerminalError, WritePhase, WriteRequest,
};

use crate::support::{Follow, Server, alive, config, gone, server, terminals};

fn attach(server: &Server, thread: &str) -> AttachRequest {
    AttachRequest {
        thread_id: thread.into(),
        terminal_id: "term-1".into(),
        cwd: Some(server.cwd()),
        ..AttachRequest::default()
    }
}

fn is(kind: &'static str) -> impl Fn(&Value) -> bool {
    move |event| event["type"] == kind
}

fn pid(value: &Value) -> anyhow::Result<i32> {
    let pid = value.as_u64().and_then(|pid| i32::try_from(pid).ok());
    pid.ok_or_else(|| anyhow::anyhow!("no pid in {value}"))
}

/// What the client is told of an error.
fn wire(error: TerminalError) -> Value {
    match RpcError::from(error) {
        RpcError::Fail(value) => value,
        other => json!(other.to_string()),
    }
}

/// Ends the server's processes and checks that they are gone.
async fn finish(server: &Server, pids: &[i32]) -> anyhow::Result<()> {
    server.terminals.shutdown().await;
    gone(pids)
}

#[tokio::test]
async fn a_new_terminal_starts_a_shell_and_keeps_its_output() -> anyhow::Result<()> {
    let server = server()?;
    let snapshot = server.terminals.open(server.open("t1", "term-1")).await?;
    let snapshot = serde_json::to_value(snapshot)?;
    assert_eq!(snapshot["status"], "running");
    assert_eq!(snapshot["cwd"], server.cwd());
    assert_eq!(snapshot["worktreePath"], Value::Null);
    assert_eq!(snapshot["label"], "Terminal 1");
    assert_eq!(
        (&snapshot["cols"], &snapshot["rows"]),
        (&json!(120), &json!(30))
    );
    assert_eq!(snapshot["sequence"], 1);
    assert_eq!(snapshot["supportsConditionalWrites"], true);
    let shell = pid(&snapshot["pid"])?;

    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    server
        .type_line("t1", "stty size; echo in-$((1+1))\n")
        .await?;
    follow.expect("in-2").await?;
    follow.expect("30 120").await?;

    // A client that comes later gets the output in its snapshot.
    let mut later = Follow::new(server.terminals.attach(attach(&server, "t1"), "v2").await?);
    let first = later.until(is("snapshot")).await?;
    assert_eq!(first["snapshot"]["pid"], snapshot["pid"]);
    assert!(later.text.contains("in-2"), "{:?}", later.text);
    finish(&server, &[shell]).await
}

#[tokio::test]
async fn a_client_that_reattaches_gets_only_what_it_missed() -> anyhow::Result<()> {
    let server = server()?;
    let request = server.open_script("t1", "echo one; read x; echo two; read x")?;
    server.terminals.open(request).await?;
    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    follow.expect("one\r\n").await?;
    let last = follow.events.last().cloned().unwrap_or_default();
    let (sequence, generation) = match last["type"].as_str() {
        Some("output") => (
            last["sequence"].as_u64(),
            follow.events[0]["snapshot"]["sessionGeneration"].clone(),
        ),
        _ => (
            last["snapshot"]["sequence"].as_u64(),
            last["snapshot"]["sessionGeneration"].clone(),
        ),
    };
    drop(follow);
    server.type_line("t1", "\n").await?;
    let mut request = attach(&server, "t1");
    request.cursor = Cursor {
        after_sequence: sequence,
        generation: generation.as_str().map(str::to_owned),
        ..Cursor::default()
    };
    let mut follow = Follow::new(server.terminals.attach(request.clone(), "v1").await?);
    follow.expect("two\r\n").await?;
    assert_eq!(follow.events[0]["snapshot"]["incremental"], true);
    assert!(!follow.text.contains("one"), "{:?}", follow.text);

    // Another generation gets all of it.
    request.cursor.generation = Some("stale:1".into());
    let mut follow = Follow::new(server.terminals.attach(request, "v1").await?);
    follow.expect("two\r\n").await?;
    assert_eq!(follow.events[0]["snapshot"].get("incremental"), None);
    assert!(follow.text.contains("one"));
    finish(&server, &[]).await
}

#[tokio::test]
async fn viewers_share_the_smallest_size() -> anyhow::Result<()> {
    let server = server()?;
    let opened = server.terminals.open(server.open("t1", "term-1")).await?;
    let shell = pid(&serde_json::to_value(opened)?["pid"])?;
    let mut wide = attach(&server, "t1");
    (wide.cols, wide.rows) = (Some(100), Some(20));
    let mut narrow = attach(&server, "t1");
    (narrow.cols, narrow.rows) = (Some(80), Some(40));
    let mut first = Follow::new(server.terminals.attach(wide, "v1").await?);
    let second = server.terminals.attach(narrow, "v2").await?;
    let event = first
        .until(|e| e["type"] == "activity" && e["cols"] == 80)
        .await?;
    assert_eq!(event["rows"], 20);
    server.type_line("t1", "stty size\n").await?;
    first.expect("20 80").await?;

    // Resizing is the viewer's own size; who is no viewer cannot override.
    server
        .terminals
        .resize("t1", "term-1", (90, 50), Some("v2"))
        .await?;
    first
        .until(|e| e["type"] == "activity" && e["cols"] == 90 && e["rows"] == 20)
        .await?;
    server
        .terminals
        .resize("t1", "term-1", (10, 10), None)
        .await?;
    drop(second);
    first
        .until(|e| e["type"] == "activity" && e["cols"] == 100)
        .await?;
    server.type_line("t1", "stty size\n").await?;
    first.expect("20 100").await?;
    finish(&server, &[shell]).await
}

#[tokio::test]
async fn an_attach_without_a_terminal_needs_a_folder() -> anyhow::Result<()> {
    let server = server()?;
    let mut request = attach(&server, "t1");
    request.cwd = None;
    let error = server.terminals.attach(request, "v1").await.err();
    assert_eq!(
        error.map(wire),
        Some(
            json!({"_tag": "TerminalSessionLookupError", "threadId": "t1", "terminalId": "term-1"})
        )
    );
    let observe = ObserveRequest {
        thread_id: "t1".into(),
        terminal_id: "term-1".into(),
        ..ObserveRequest::default()
    };
    assert!(
        server
            .terminals
            .observe(observe.clone(), "v1")
            .await
            .is_err()
    );

    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    let first = follow.until(is("snapshot")).await?;
    let shell = pid(&first["snapshot"]["pid"])?;
    let mut observed = Follow::new(server.terminals.observe(observe, "v2").await?);
    observed.until(is("snapshot")).await?;
    server.type_line("t1", "echo seen-$((2+2))\n").await?;
    observed.expect("seen-4").await?;
    finish(&server, &[shell]).await
}

#[tokio::test]
async fn a_bad_folder_is_refused() -> anyhow::Result<()> {
    let server = server()?;
    let file = server.home.path().join("file");
    std::fs::write(&file, "")?;
    for (cwd, tag) in [
        (server.home.path().join("none"), "TerminalCwdNotFoundError"),
        (file, "TerminalCwdNotDirectoryError"),
    ] {
        let mut request = server.open("t1", "term-1");
        request.cwd = cwd.display().to_string();
        let error = server.terminals.open(request).await.err().map(wire);
        assert_eq!(error, Some(json!({"_tag": tag, "cwd": cwd})));
    }
    finish(&server, &[]).await
}

#[tokio::test]
async fn an_exited_terminal_keeps_its_output_until_opened_again() -> anyhow::Result<()> {
    let server = server()?;
    let request = server.open_script("t1", "echo bye; exit 3")?;
    server.terminals.open(request.clone()).await?;
    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    follow.expect("bye").await?;
    let snapshot = follow.until(is("snapshot")).await?;
    if snapshot["snapshot"]["status"] != "exited" {
        let exit = follow.until(is("exited")).await?;
        assert_eq!(
            (&exit["exitCode"], &exit["exitSignal"]),
            (&json!(3), &json!(0))
        );
    }
    // Input for a shell that exited goes nowhere.
    server.type_line("t1", "x\n").await?;
    let mut again = Follow::new(server.terminals.attach(attach(&server, "t1"), "v2").await?);
    let first = again.until(is("snapshot")).await?;
    assert_eq!(first["snapshot"]["status"], "exited");
    assert_eq!(first["snapshot"]["exitCode"], 3);
    assert_eq!(first["snapshot"]["pid"], Value::Null);
    assert!(again.text.contains("bye"));

    let reopened = serde_json::to_value(server.terminals.open(request).await?)?;
    assert_eq!(reopened["status"], "running");
    assert!(
        !reopened["history"]
            .as_str()
            .unwrap_or("bye")
            .contains("bye")
    );
    finish(&server, &[]).await
}

#[tokio::test]
async fn another_environment_restarts_the_shell() -> anyhow::Result<()> {
    let server = server()?;
    let mut request = server.open("t1", "term-1");
    let first = serde_json::to_value(server.terminals.open(request.clone()).await?)?;
    let same = serde_json::to_value(server.terminals.open(request.clone()).await?)?;
    assert_eq!(same["pid"], first["pid"]);
    request.env.insert("GREETING".into(), "moin".into());
    let second = serde_json::to_value(server.terminals.open(request).await?)?;
    assert_ne!(second["pid"], first["pid"]);
    assert_eq!(second["history"], "");
    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    server
        .type_line("t1", "echo $GREETING-$T3CODE_THREAD_ID\n")
        .await?;
    follow.expect("moin-t1").await?;
    finish(&server, &[pid(&first["pid"])?, pid(&second["pid"])?]).await
}

#[tokio::test]
async fn clearing_empties_the_scrollback() -> anyhow::Result<()> {
    let server = server()?;
    let request = server.open_script("t1", "echo old; read x; echo new; read x")?;
    server.terminals.open(request).await?;
    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    follow.expect("old\r\n").await?;
    server.terminals.clear("t1", "term-1").await?;
    follow.until(is("cleared")).await?;
    server.type_line("t1", "\n").await?;
    follow.expect("new\r\n").await?;
    let mut later = Follow::new(server.terminals.attach(attach(&server, "t1"), "v2").await?);
    later.expect("new\r\n").await?;
    assert!(!later.text.contains("old"), "{:?}", later.text);
    let error = server.terminals.clear("t1", "term-9").await.err().map(wire);
    assert_eq!(
        error.map(|e| e["_tag"].clone()),
        Some(json!("TerminalSessionLookupError"))
    );
    finish(&server, &[]).await
}

#[tokio::test]
async fn closing_ends_the_shell_and_a_resuming_client_does_not_bring_it_back() -> anyhow::Result<()>
{
    let server = server()?;
    let first = server.terminals.open(server.open("t1", "term-1")).await?;
    let second = server.terminals.open(server.open("t1", "term-2")).await?;
    let pids = [
        pid(&serde_json::to_value(first)?["pid"])?,
        pid(&serde_json::to_value(second)?["pid"])?,
    ];
    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    let mut close = CloseRequest {
        thread_id: "t1".into(),
        terminal_id: Some("term-1".into()),
        expected_pid: Some(1),
        ..CloseRequest::default()
    };
    server.terminals.close(close.clone()).await?;
    assert!(alive(pids[0]), "closed for another process");
    close.expected_pid = Some(pids[0]);
    server.terminals.close(close).await?;
    follow.until(is("closed")).await?;
    gone(&pids[..1])?;
    assert!(alive(pids[1]));

    let mut resume = attach(&server, "t1");
    resume.resume = true;
    let mut resumed = Follow::new(server.terminals.attach(resume, "v2").await?);
    assert_eq!(resumed.until(|_| true).await?["type"], "closed");
    let all = CloseRequest {
        thread_id: "t1".into(),
        ..CloseRequest::default()
    };
    server.terminals.close(all).await?;
    gone(&pids)?;
    finish(&server, &[]).await
}

#[tokio::test]
async fn split_pastes_keep_other_input_out() -> anyhow::Result<()> {
    let server = server()?;
    let request = server.open_script(
        "t1",
        "stty raw -echo; echo ready; head -c 27 | od -An -c; sleep 30",
    )?;
    server.terminals.open(request).await?;
    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    follow.expect("ready").await?;
    let write = |data: &str, phase| WriteRequest {
        thread_id: "t1".into(),
        terminal_id: "term-1".into(),
        data: data.into(),
        bracketed_paste: phase,
        ..WriteRequest::default()
    };
    let terminals = server.terminals.clone();
    let paste = |data: &str, phase| terminals.write(write(data, Some(phase)), Some("v1"), None);
    let cause =
        |result: Result<bool, TerminalError>| result.err().map(|e| wire(e)["cause"].clone());
    assert_eq!(
        cause(paste("x", WritePhase::Continue).await),
        Some(json!("Split terminal write is no longer active"))
    );
    assert_eq!(
        cause(paste("x", WritePhase::Start).await),
        Some(json!("Missing start of bracketed paste"))
    );
    paste("\u{1b}[200~ab", WritePhase::Start).await?;
    // Another viewer's keys wait for the end of the paste.
    let other = server.terminals.clone();
    let queued = tokio::spawn(async move { other.write(write("Z", None), Some("v2"), None).await });
    tokio::task::yield_now().await;
    assert_eq!(
        cause(paste("cd", WritePhase::End).await),
        Some(json!("Missing end of bracketed paste"))
    );
    paste("cd\u{1b}[20", WritePhase::Continue).await?;
    paste("1~", WritePhase::End).await?;
    queued.await??;
    // Start, "abcd", end and "Z": 17 bytes of the 27.
    paste("\u{1b}[200~ef", WritePhase::Start).await?;
    paste("", WritePhase::Abort).await?;
    follow.expect("Z").await?;
    follow.expect("e").await?;
    let typed: String = follow
        .text
        .split_once("ready")
        .map_or("", |(_, rest)| rest)
        .into();
    let typed: String = typed.split_whitespace().collect();
    assert!(
        typed.starts_with("033[200~abcd033[201~Z033[200~ef"),
        "{typed}"
    );
    finish(&server, &[]).await
}

#[tokio::test]
async fn a_long_line_waits_until_the_shell_reads_raw() -> anyhow::Result<()> {
    let server = server()?;
    let request = server.open_script(
        "t1",
        "sleep 1; stty -icanon -echo; head -c 6001 | wc -c; sleep 30",
    )?;
    server.terminals.open(request).await?;
    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    let line = format!("{}\n", "a".repeat(6000));
    server.type_line("t1", &line).await?;
    follow.expect("6001").await?;
    finish(&server, &[]).await
}

#[tokio::test]
async fn expected_process_and_unknown_terminals_are_checked() -> anyhow::Result<()> {
    let server = server()?;
    let write = |pid: Option<i32>| WriteRequest {
        thread_id: "t1".into(),
        terminal_id: "term-1".into(),
        data: "\n".into(),
        expected_pid: pid,
        ..WriteRequest::default()
    };
    let tag = |result: Result<bool, TerminalError>| result.err().map(|e| wire(e)["_tag"].clone());
    assert_eq!(
        tag(server.terminals.write(write(None), None, None).await),
        Some(json!("TerminalSessionLookupError"))
    );
    assert_eq!(
        tag(server.terminals.write(write(Some(5)), None, None).await),
        Some(json!("TerminalProcessChangedError"))
    );
    let opened = server.terminals.open(server.open("t1", "term-1")).await?;
    let shell = pid(&serde_json::to_value(opened)?["pid"])?;
    assert_eq!(
        tag(server
            .terminals
            .write(write(Some(shell + 1)), None, None)
            .await),
        Some(json!("TerminalProcessChangedError"))
    );
    assert!(
        server
            .terminals
            .write(write(Some(shell)), None, None)
            .await?
    );
    let refuse: talia_terminal::Authorize = Arc::new(|| Box::pin(async { false }));
    assert!(
        !server
            .terminals
            .write(write(None), None, Some(refuse))
            .await?
    );
    finish(&server, &[shell]).await
}

#[tokio::test]
async fn a_terminal_finds_the_agents_this_server_installed() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir()?;
    let data = home.path().join("data");
    let platform = talia_acp_registry::index::platform().context("no platform")?;
    let installed = data.join("tools/goose/1.0.0").join(platform);
    std::fs::create_dir_all(&installed)?;
    let program = installed.join("talia-test-agent");
    std::fs::write(&program, "#!/bin/sh\necho managed-$((40+2))\n")?;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
    let mut config = config(home.path());
    config.data_dir = Some(data);
    let server = Server {
        terminals: terminals(config),
        home,
    };
    let request = server.open_script("t1", "talia-test-agent; read x")?;
    let terminal = server.terminals.open(request).await?;
    let terminal = serde_json::to_value(terminal)?;
    let mut follow = Follow::new(server.terminals.attach(attach(&server, "t1"), "v1").await?);
    follow.expect("managed-42").await?;
    finish(&server, &[pid(&terminal["pid"])?]).await
}
