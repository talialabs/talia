//! Which MCP servers did not start. `parity/scenarios/15-mcp-servers.mjs`
//! compares the common cases with upstream; these are the others.

use serde_json::{Value, from_value, json};
use talia_provider::{McpProject, McpServer, McpSession, McpSessions, McpTools, Secret};

fn read<T: serde::de::DeserializeOwned>(value: Value) -> T {
    from_value(value).unwrap()
}

fn session(thread: &str, subagent: bool) -> McpSession {
    let server = |name: &str| McpServer {
        name: name.to_owned(),
        transport: read(json!({"type": "stdio", "command": name, "args": [], "env": []})),
    };
    McpSession {
        thread_id: read(json!(thread)),
        instance_id: read(json!("claudeAgent")),
        credential_id: "credential".to_owned(),
        endpoint: String::new(),
        authorization: Secret::new(String::new()),
        capabilities: Default::default(),
        subagent,
        tools: McpTools {
            servers: vec![server("machine"), server("project")],
            ..McpTools::default()
        },
        project: Some(McpProject {
            id: read(json!("project-1")),
            servers: ["project".to_owned()].into(),
        }),
        missing_tools: Default::default(),
    }
}

fn shown(sessions: &McpSessions) -> Value {
    let failures = sessions.startup_failures().borrow().clone();
    let failures = failures.into_iter();
    let shown = failures.map(|failed| {
        let failure = failed.failure;
        json!([
            failure.name,
            failure.defined_by.as_str(),
            failure.project_id,
            failure.sign_in
        ])
    });
    shown.collect()
}

#[test]
fn a_failure_says_where_the_server_comes_from() {
    let sessions = McpSessions::default();
    sessions.set(session("one", false));
    sessions.set(session("child", true));
    let (one, child) = (read(json!("one")), read(json!("child")));
    let claude = read(json!("claudeAgent"));
    let mut changes = sessions.startup_failures();
    let mut news = move || {
        let news = changes.has_changed().unwrap();
        changes.mark_unchanged();
        news
    };

    sessions.failed_to_start(&child, &claude, "machine", None);
    sessions.started(&one, &claude, "machine");
    assert!(!news());
    for name in ["machine", "project", "own"] {
        sessions.failed_to_start(&one, &claude, name, None);
    }
    assert!(news());
    let all = json!([
        ["machine", "settings", null, null],
        ["project", "project", "project-1", null],
        ["own", "agent", "project-1", null],
    ]);
    assert_eq!(shown(&sessions), all);

    // The same again is no news, a sign-in is.
    sessions.failed_to_start(&one, &claude, "own", None);
    assert!(!news());
    let sign_in = json!({"threadId": "one", "providerThreadId": "provider-one"});
    sessions.failed_to_start(&one, &claude, "own", Some(read(sign_in.clone())));
    assert!(news());
    assert_eq!(shown(&sessions)[2][3], sign_in);

    // Another instance has its own list.
    sessions.started(&one, &read(json!("other")), "machine");
    assert!(!news());
    sessions.started(&one, &claude, "machine");
    sessions.clear_startup_failures(|failure| failure.name == "own");
    assert_eq!(
        shown(&sessions),
        json!([["project", "project", "project-1", null]])
    );
}
