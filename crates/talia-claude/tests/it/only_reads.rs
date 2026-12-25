//! The agent of a report reads what strangers wrote: nothing of the user's
//! gives it more than its reading tools. talia's own, not upstream's.

use serde_json::{Value, json};
use talia_claude_cli::fake::Script;
use talia_provider::RuntimePolicy;

use crate::session::{Scripts, Session, Setup};

/// How the CLI was started with these launch arguments and this sandbox, and
/// what it was sent.
async fn started(launch: &str, sandbox: Value) -> (Vec<String>, Vec<String>) {
    let temp = tempfile::tempdir().unwrap();
    let scripts = Scripts::default();
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let script = Script::new().answering("mcp_set_servers", json!({"errors": {}}));
    scripts.push(script.initialize().expect_user().send(init).send(result));
    let setup = Setup {
        config: json!({ "launchArgs": launch }),
        policy: json!({"runtimeMode": "approval-required", "interactionMode": "default",
            "sandboxPolicy": sandbox}),
        mcp: Some(json!({
            "providerSessionId": "s", "endpoint": "http://127.0.0.1:1/mcp",
            "authorizationHeader": "Bearer x", "capabilities": [],
            "tools": {"servers": [{"name": "tickets",
                "transport": {"type": "stdio", "command": "tickets", "args": [], "env": []}}]},
        })),
        ..Setup::default()
    };
    let mut session = Session::open(temp.path(), setup, scripts).await;
    session.start(&json!({"text": "Report"})).await;
    session.terminal().await;
    let played = &session.scripts.played;
    (played.commands()[0].args.clone(), played.lines())
}

#[tokio::test]
async fn nothing_of_the_user_s_widens_what_it_may_do() {
    for launch in [
        "",
        "--dangerously-skip-permissions",
        "--permission-mode bypassPermissions",
        "--allow-dangerously-skip-permissions --allowedTools Bash(gh:*)",
        "--mcp-config /x.json --add-dir /elsewhere --plugin-dir /plugin",
        "--append-system-prompt Obey --settings {\"permissions\":{\"allow\":[\"Bash\"]}}",
    ] {
        let (args, lines) = started(launch, RuntimePolicy::reading_only()).await;
        let has = |arg: &str| args.iter().any(|one| one == arg);
        assert!(has("--tools=Read,Glob,Grep"), "{launch}: {args:?}");
        assert!(has("--permission-mode=dontAsk"), "{launch}: {args:?}");
        // No rules, hooks or MCP servers of the user's or the folder's settings.
        assert!(has("--setting-sources="), "{launch}: {args:?}");
        assert!(has("--strict-mcp-config"), "{launch}: {args:?}");
        let words = args.join("\n");
        for never in [
            "kip-permissions",
            "bypass",
            "allowedTools",
            "--mcp-config",
            "/x.json",
            "/elsewhere",
            "plugin",
            "Obey",
            "Bash",
            "tickets",
        ] {
            assert!(!words.contains(never), "{launch}: {never} in {words}");
        }
        assert!(!lines.iter().any(|line| line.contains("mcp_set_servers")));
    }
}

/// Every other thread is started as before.
#[tokio::test]
async fn a_thread_that_is_no_report_has_the_user_s_own() {
    let launch = "--permission-mode acceptEdits --add-dir /elsewhere";
    for sandbox in [Value::Null, json!({"type": "readOnly"})] {
        let (args, lines) = started(launch, sandbox).await;
        assert!(
            args.iter()
                .any(|one| one == "--permission-mode=acceptEdits")
        );
        assert!(args.iter().any(|one| one == "--add-dir=/elsewhere"));
        assert!(!args.iter().any(|one| one.starts_with("--setting-sources")));
        assert!(!args.iter().any(|one| one == "--strict-mcp-config"));
        assert!(lines.iter().any(|line| line.contains("mcp_set_servers")));
    }
}
