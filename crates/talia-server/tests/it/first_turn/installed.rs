//! The main path with the installed `claude`, by hand only.

use std::os::unix::fs::PermissionsExt;

use super::*;

/// The variable that names the folder with the login the installed `claude` may
/// use, as `CLAUDE_CONFIG_DIR`. There is no default: whoever runs the test
/// decides whose account it is.
const LOGIN: &str = "TALIA_TEST_CLAUDE_CONFIG_DIR";

/// The installed `claude` with a login and nothing else of its owner: no hooks,
/// plugins or MCP servers, which could act on the owner's behalf. What talia
/// itself says about settings and plugins is dropped.
fn use_installed_claude(home: &Home) -> PathBuf {
    let login = std::env::var_os(LOGIN).unwrap_or_else(|| panic!("{LOGIN} is not set"));
    let login = PathBuf::from(login);
    assert!(login.is_dir(), "{LOGIN} is not a folder");
    let path = std::env::var_os("PATH").expect("a PATH");
    let claude = std::env::split_paths(&path)
        .map(|folder| folder.join("claude"))
        .find(|file| file.is_file())
        .expect("an installed claude");
    let wrapper = home.path().join("claude");
    let script = format!(
        r#"#!/bin/sh
skip=
for arg do
  shift
  if [ -n "$skip" ]; then skip=; continue; fi
  case "$arg" in
    --setting-sources|--plugin-dir) skip=1 ;;
    --setting-sources=*|--plugin-dir=*) ;;
    *) set -- "$@" "$arg" ;;
  esac
done
exec '{}' "$@" --strict-mcp-config --setting-sources project
"#,
        claude.display()
    );
    std::fs::write(&wrapper, script).expect("the wrapper");
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).expect("a mode");
    assert_nothing_else_is_loaded(home, &wrapper, &login);
    use_claude(home, &wrapper);
    login
}

/// Asks for the `init` message with a command that no model answers. The CLI
/// always names the plugins it is built with.
fn assert_nothing_else_is_loaded(home: &Home, program: &Path, login: &Path) {
    let output = std::process::Command::new(program)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home.path().join("home"))
        .env("CLAUDE_CONFIG_DIR", login)
        .current_dir(home.project())
        .args(["-p", "--output-format", "stream-json", "--verbose"])
        .args(["--setting-sources=user,project,local", "/cost"])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("claude runs");
    let output = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<Value> = output
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let init = lines.iter().find(|line| line["subtype"] == "init");
    let init = init.expect("an init message");
    assert_eq!(init["mcp_servers"], json!([]), "MCP servers are loaded");
    let plugins = init["plugins"].as_array().expect("a list of plugins");
    let foreign: Vec<&Value> = plugins
        .iter()
        .filter(|plugin| {
            let source = plugin["source"].as_str().unwrap_or_default();
            !source.ends_with("@builtin")
        })
        .collect();
    assert!(foreign.is_empty(), "plugins are loaded: {foreign:?}");
    let hooks = lines.iter().any(|line| {
        line["subtype"]
            .as_str()
            .is_some_and(|kind| kind.starts_with("hook_"))
    });
    assert!(!hooks, "hooks ran");
}

async fn start_with_login(home: &Home, login: &Path) -> Server {
    let mut command = command(home);
    command.env("CLAUDE_CONFIG_DIR", login);
    Server::spawn(command).await
}

/// What the agent said in a run, as stored.
fn said(home: &Home, run: &str) -> String {
    let events = Stored::read(home).events;
    let mut texts: Vec<(String, String)> = Vec::new();
    for (_, payload) in &events {
        if payload["type"] == "assistant_message" && payload["runId"] == run {
            let text = |key: &str| payload[key].as_str().unwrap_or_default().to_owned();
            texts.retain(|(id, _)| *id != text("id"));
            texts.push((text("id"), text("text")));
        }
    }
    let texts: Vec<String> = texts.into_iter().map(|(_, text)| text).collect();
    texts.join("\n")
}

/// The same way with the installed `claude`. It uses a real account, so it only
/// runs by hand:
///
/// `TALIA_TEST_CLAUDE_CONFIG_DIR=<folder> cargo test -p talia-server --test it
/// installed_claude -- --ignored --nocapture`
#[tokio::test]
#[ignore = "asks the real Claude, with the login the runner names"]
async fn a_thread_with_the_installed_claude() {
    let home = Home::new();
    let login = use_installed_claude(&home);
    let server = start_with_login(&home, &login).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_with("claude-haiku-4-5").await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    watch.patience = Duration::from_secs(120);

    let first = path.send("first", "Reply with one word: pineapple").await;
    let end = watch.ended(&mut path.client, &first).await;
    println!("answer: {end}: {}", said(&home, &first));
    assert_eq!(end, "completed", "{}", path.trouble());
    assert!(said(&home, &first).to_lowercase().contains("pineapple"));

    let tool = "Run `echo talia-$((40+2))` with the Bash tool and reply with its output only.";
    let tool = path.send("tool", tool).await;
    let end = watch.ended(&mut path.client, &tool).await;
    println!("tool: {end}: {}", said(&home, &tool));
    assert_eq!(end, "completed", "{}", path.trouble());
    assert!(said(&home, &tool).contains("talia-42"));
    let ran = watch.items.iter().any(|item| {
        let payload = &item["event"]["payload"];
        payload["type"] == "command_execution" && payload["status"] == "completed"
    });
    assert!(ran, "no tool call: {}", path.trouble());

    let wait = "Run this with the Bash tool, in the foreground: \
                python3 -c 'import time; time.sleep(100)'";
    let wait = path.send("wait", wait).await;
    watch
        .until(&mut path.client, "running tool", |items| {
            items.iter().any(|item| {
                let payload = &item["event"]["payload"];
                payload["type"] == "command_execution"
                    && payload["status"] == "running"
                    && payload["runId"] == wait.as_str()
            })
        })
        .await;
    path.dispatch(json!({
        "type": "thread.stop", "commandId": "command-stop", "threadId": THREAD,
    }))
    .await;
    let end = watch.ended(&mut path.client, &wait).await;
    println!("stop: {end}");
    assert_eq!(end, "interrupted", "{}", path.trouble());

    let after = "Without running anything: what did the first command print? Only that.";
    let after = path.send("after", after).await;
    let end = watch.ended(&mut path.client, &after).await;
    println!("after the Stop: {end}: {}", said(&home, &after));
    assert_eq!(end, "completed", "{}", path.trouble());
    assert!(said(&home, &after).contains("talia-42"));

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    println!("problems: {:#?}", Stored::read(&home).problems(&log.text()));

    let server = start_with_login(&home, &login).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let mut watch = Watch::open(&home, &mut path.client).await;
    watch.patience = Duration::from_secs(120);
    let shown = talia_json::stringify(&json!(watch.items));
    assert!(shown.contains("talia-42"), "{shown}");
    let again = "Which fruit did I ask you for at the start? One word.";
    let again = path.send("again", again).await;
    let end = watch.ended(&mut path.client, &again).await;
    println!("after the restart: {end}: {}", said(&home, &again));
    assert_eq!(end, "completed", "{}", path.trouble());
    assert!(said(&home, &again).to_lowercase().contains("pineapple"));
    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}
