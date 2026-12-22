//! Histories on disk and what a server finds there after a restart.

use std::path::PathBuf;

use serde_json::Value;
use talia_terminal::{AttachRequest, CloseRequest, files};

use crate::support::{Follow, Server, config, server, terminals};

fn attach(server: &Server, thread: &str) -> AttachRequest {
    AttachRequest {
        thread_id: thread.into(),
        terminal_id: "term-1".into(),
        cwd: Some(server.cwd()),
        ..AttachRequest::default()
    }
}

fn close(thread: &str, delete_history: bool) -> CloseRequest {
    CloseRequest {
        thread_id: thread.into(),
        delete_history,
        ..CloseRequest::default()
    }
}

fn logs(server: &Server) -> PathBuf {
    server.home.path().join("logs")
}

fn names(server: &Server) -> anyhow::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(logs(server))? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

/// The history a fresh attach is given.
async fn attached(server: &Server, thread: &str) -> anyhow::Result<String> {
    let stream = server.terminals.attach(attach(server, thread), "v").await?;
    let mut follow = Follow::new(stream);
    let first = follow.until(|event| event["type"] == "snapshot").await?;
    let history = first["snapshot"]["history"].as_str();
    Ok(history.map(str::to_owned).unwrap_or_default())
}

/// Runs a script that prints and then waits, until `text` came.
async fn printed(server: &Server, thread: &str, script: &str, text: &str) -> anyhow::Result<()> {
    let request = server.open_script(thread, script)?;
    server.terminals.open(request).await?;
    let stream = server.terminals.attach(attach(server, thread), "v").await?;
    Follow::new(stream).expect(text).await
}

#[tokio::test]
async fn output_is_on_disk_after_a_close_and_comes_back() -> anyhow::Result<()> {
    let server = server()?;
    printed(&server, "t1", "echo kept; read x", "kept\r\n").await?;
    server.terminals.close(close("t1", false)).await?;
    let path = logs(&server).join("terminal_dDE.log");
    assert_eq!(std::fs::read_to_string(&path)?, "kept\r\n");

    // A shell that is running again adds nothing of its own yet.
    let history = attached(&server, "t1").await?;
    assert!(history.starts_with("kept\r\n"), "{history:?}");
    server.terminals.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_server_that_starts_again_finds_the_terminal() -> anyhow::Result<()> {
    let server = server()?;
    printed(
        &server,
        "t1",
        "printf 'before\\n\\033[?1049h'; read x",
        "before",
    )
    .await?;
    server.terminals.shutdown().await;

    let next = Server {
        terminals: terminals(config(server.home.path())),
        home: server.home,
    };
    let history = attached(&next, "t1").await?;
    assert!(history.starts_with("before\r\n"), "{history:?}");
    // What the old shell had switched on is switched off again.
    let reset = talia_terminal::history::INHERITED_INPUT_RESET;
    assert!(history.contains("\u{1b}[?1049l"), "{history:?}");
    assert!(history.contains(reset), "{history:?}");
    next.terminals.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn deleting_with_a_close_leaves_no_file() -> anyhow::Result<()> {
    let server = server()?;
    printed(&server, "t1", "echo secret; read x", "secret").await?;
    server.terminals.close(close("t1", true)).await?;
    assert_eq!(names(&server)?, Vec::<String>::new());
    server.terminals.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn deleting_a_thread_takes_all_its_files_and_no_others() -> anyhow::Result<()> {
    let server = server()?;
    server.terminals.open(server.open("t1", "term-2")).await?;
    printed(&server, "t1", "echo one; read x", "one").await?;
    printed(&server, "t2", "echo two; read x", "two").await?;
    let folder = logs(&server);
    // Upstream's old name for a thread's first terminal.
    std::fs::write(folder.join("t1.log"), "old")?;
    server.terminals.close(close("t1", true)).await?;
    let left = names(&server)?;
    server.terminals.shutdown().await;
    assert_eq!(left.len(), usize::from(!left.is_empty()), "{left:?}");
    assert!(
        left.iter().all(|name| name.starts_with("terminal_dDI")),
        "{left:?}"
    );
    Ok(())
}

#[tokio::test]
async fn an_old_name_is_moved_and_a_long_file_cut() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let mut config = config(home.path());
    config.history_line_limit = 3;
    let server = Server {
        terminals: terminals(config),
        home,
    };
    let folder = logs(&server);
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("a_b.log"), "1\n2\n3\n4\n")?;
    server.terminals.open(server.open("a:b", "term-1")).await?;
    let current = files::name("a:b", "term-1");
    assert_eq!(names(&server)?, vec![current.clone()]);
    let kept = std::fs::read_to_string(folder.join(current))?;
    assert!(kept.starts_with("2\n3\n4\n"), "{kept:?}");
    server.terminals.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn clearing_empties_the_file() -> anyhow::Result<()> {
    let server = server()?;
    printed(&server, "t1", "echo gone; read x", "gone").await?;
    server.terminals.clear("t1", "term-1").await?;
    server.terminals.shutdown().await;
    let path = logs(&server).join("terminal_dDE.log");
    assert_eq!(std::fs::read_to_string(path)?, "");
    Ok(())
}

#[test]
fn a_tail_starts_after_what_it_cut() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let path = home.path().join("h.log");
    // The limit falls inside a title sequence, and then inside a character.
    std::fs::write(&path, "ab\u{1b}]0;title\u{7}cd")?;
    assert_eq!(files::read_tail(&path, 6)?, ("cd".to_owned(), true));
    std::fs::write(&path, "xé€z")?;
    assert_eq!(files::read_tail(&path, 3)?, ("z".to_owned(), true));
    assert_eq!(files::read_tail(&path, 100)?, ("xé€z".to_owned(), false));
    Ok(())
}

#[test]
fn long_ids_are_hashed() {
    let long = "x".repeat(200);
    let name = files::name(&long, "term-1");
    assert!(name.starts_with("terminal_sha256."), "{name}");
    assert!(name.len() <= 143, "{name}");
    let value = Value::from(files::names(&long, "term-1"));
    assert_eq!(value.as_array().map(Vec::len), Some(3), "{value}");
}
