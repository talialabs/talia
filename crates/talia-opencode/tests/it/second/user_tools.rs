//! The user's MCP servers and skills.

use talia_contracts::McpServerTransport;
use talia_provider::McpServer;

use super::*;

fn server(name: &str, transport: Value) -> McpServer {
    let transport: McpServerTransport = serde_json::from_value(transport).unwrap();
    McpServer {
        name: name.to_owned(),
        transport,
    }
}

fn set(mcp: &McpSessions, servers: Vec<McpServer>) {
    mcp.set(McpSession {
        thread_id: serde_json::from_value(json!("thread")).unwrap(),
        instance_id: serde_json::from_value(json!("opencode")).unwrap(),
        credential_id: "credential".to_owned(),
        endpoint: "http://127.0.0.1:9/mcp".to_owned(),
        authorization: Secret::new("Bearer token"),
        capabilities: Default::default(),
        subagent: false,
        tools: McpTools {
            servers,
            ..McpTools::default()
        },
        project: None,
        missing_tools: Default::default(),
    });
}

fn docs() -> McpServer {
    let env = json!([
        {"name": "KEY", "value": "v"},
        {"name": "GONE", "value": "", "valueRedacted": true},
    ]);
    let transport = json!({"type": "stdio", "command": "docs", "args": ["-q"], "env": env});
    server("docs", transport)
}

fn wiki() -> McpServer {
    let headers = json!([{"name": "X-Wiki", "value": "w"}]);
    let transport = json!({"type": "http", "url": "http://127.0.0.1:9/wiki", "headers": headers});
    server("wiki", transport)
}

/// What was asked of the user's servers since `from`: method, name and body.
fn asked(second: &Second, from: usize) -> Vec<(String, String, Value)> {
    let calls = second.calls();
    let of = calls.iter().skip(from).filter_map(|(call, body)| {
        let (method, path) = call.split_once(' ')?;
        let name = path.strip_prefix("/api/experimental/mcp/t3u-")?;
        // What follows the thread's prefix.
        let (_, name) = name.split_once('-')?;
        Some((method.to_owned(), name.to_owned(), body.clone()))
    });
    let mut asked: Vec<_> = of.collect();
    asked.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    asked
}

fn names(asked: &[(String, String, Value)]) -> Vec<String> {
    let name = |(method, name, _): &(String, String, Value)| format!("{method} {name}");
    asked.iter().map(name).collect()
}

/// The effects of the rules for each of the user's servers, as last written.
fn rules(second: &Second) -> Vec<String> {
    let calls = second.calls();
    let written = calls
        .iter()
        .rev()
        .find_map(|(_, body)| body["permissions"].as_array());
    let of = written.unwrap().iter().filter_map(|rule| {
        let action = rule["action"].as_str()?.strip_prefix("t3u-")?;
        let (_, name) = action.split_once('-')?;
        Some(format!("{} {name}", rule["effect"].as_str()?))
    });
    of.collect()
}

/// Runs a turn to its end, and returns how many calls there were before it.
async fn turn(second: &mut Second, text: &str) -> usize {
    let from = second.calls().len();
    second.start(text).await;
    second.execution("session.execution.started");
    second.execution("session.execution.succeeded");
    second.ended().await;
    from
}

#[tokio::test]
async fn the_users_servers_are_registered_for_each_turn_and_removed_once_gone() {
    let mcp = Arc::new(McpSessions::default());
    set(&mcp, vec![docs(), wiki()]);
    let mut second = Second::with(Arc::clone(&mcp)).await;

    let from = turn(&mut second, "one").await;
    let added = asked(&second, from);
    assert_eq!(names(&added), ["PUT docs", "PUT wiki"]);
    assert_eq!(
        added[0].2,
        json!({"config": {"type": "local", "command": ["docs", "-q"], "environment": {"KEY": "v"}}})
    );
    assert_eq!(
        added[1].2,
        json!({"config": {
            "type": "remote", "url": "http://127.0.0.1:9/wiki", "headers": {"X-Wiki": "w"},
        }})
    );
    assert_eq!(rules(&second), ["allow docs_*", "allow wiki_*"]);

    // One that cannot be removed stays denied, and is tried again.
    set(&mcp, vec![docs()]);
    second.server.world().mcp_removal = Some("UnknownError");
    for text in ["two", "three"] {
        let from = turn(&mut second, text).await;
        assert_eq!(names(&asked(&second, from)), ["DELETE wiki", "PUT docs"]);
        assert_eq!(rules(&second), ["allow docs_*", "deny wiki_*"]);
    }

    // A server OpenCode no longer has counts as removed.
    second.server.world().mcp_removal = Some("McpServerNotFoundError");
    turn(&mut second, "four").await;
    let from = turn(&mut second, "five").await;
    assert_eq!(names(&asked(&second, from)), ["PUT docs"]);
    assert_eq!(rules(&second), ["allow docs_*"]);

    second.server.world().mcp_removal = None;
    let from = second.calls().len();
    second.runtime.close().await;
    assert_eq!(names(&asked(&second, from)), ["DELETE docs"]);
}

#[tokio::test]
async fn a_thread_that_is_forgotten_gives_its_servers_back() {
    let mcp = Arc::new(McpSessions::default());
    set(&mcp, vec![docs(), wiki()]);
    let mut second = Second::with(Arc::clone(&mcp)).await;
    turn(&mut second, "one").await;

    second.server.world().mcp_removal = Some("UnknownError");
    let from = second.calls().len();
    let unload = second.runtime.unload_thread(&second.thread, false);
    unload.await.unwrap();
    assert_eq!(names(&asked(&second, from)), ["DELETE docs", "DELETE wiki"]);

    // Those that stayed are tried again when the session closes.
    second.server.world().mcp_removal = None;
    let from = second.calls().len();
    second.runtime.close().await;
    assert_eq!(names(&asked(&second, from)), ["DELETE docs", "DELETE wiki"]);
}

#[tokio::test]
async fn a_skill_a_message_names_goes_with_it() {
    let mut second = Second::open().await;
    let from = turn(
        &mut second,
        "use $parity-review, $nothing and $parity-review",
    )
    .await;
    let calls = second.calls();
    let prompt = calls
        .iter()
        .skip(from)
        .find(|(call, _)| call.ends_with("/prompt"));
    assert_eq!(
        prompt.unwrap().1["skills"],
        json!([{"id": "parity-review"}])
    );
}
