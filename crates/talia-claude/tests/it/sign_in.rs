//! The CLI's own sign-in to an MCP server, asked of a session's live process.

use serde_json::{Value, json};
use talia_claude_cli::fake::{Script, Step};
use talia_provider::{AdapterError, McpSignInError};

use crate::session::{Scripts, Session, Setup, soon};

/// One turn, after which the CLI stays and is asked.
fn turn() -> Script {
    let init = json!({"type": "system", "subtype": "init", "uuid": "u"});
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "uuid": "r", "result": ""});
    let script = Script::new().initialize().expect_user();
    script.send(init).send(result)
}

/// Expects the request and answers it.
fn answers(script: Script, request: Value, response: Value) -> Script {
    let name = request["subtype"].as_str().unwrap().to_owned();
    let pattern = json!({"type": "control_request", "request": request});
    let save = Some(name.clone());
    let script = script.step(Step::Expect { pattern, save });
    script.reply(&name, response)
}

fn detail<T: std::fmt::Debug>(result: Result<T, McpSignInError>) -> String {
    match result {
        Err(McpSignInError::Refused(detail)) => detail,
        other => panic!("not refused: {other:?}"),
    }
}

#[tokio::test]
async fn a_server_is_signed_in_by_the_cli() {
    let temp = tempfile::tempdir().unwrap();
    let authenticate = json!({"subtype": "mcp_authenticate", "serverName": "docs"});
    let status = json!({"subtype": "mcp_status"});
    let waiting = json!({"mcpServers": [{"name": "docs", "status": "needs-auth"}]});
    let connected = json!({"mcpServers": [{"name": "docs", "status": "connected"}]});
    let callback = json!({"subtype": "mcp_oauth_callback_url", "serverName": "docs",
        "callbackUrl": "http://localhost:3/cb?code=made-up"});
    let reconnect = json!({"subtype": "mcp_reconnect", "serverName": "docs"});

    let page = json!({"authUrl": "https://id.test/authorize", "requiresUserAction": true});
    let script = answers(turn(), authenticate.clone(), page);
    // Nothing to approve, whatever address it names.
    let done = json!({"authUrl": "https://id.test/authorize", "requiresUserAction": false});
    let script = answers(script, authenticate.clone(), done);
    let script = answers(script, authenticate, json!({"authUrl": 1}));
    let script = answers(script, status.clone(), waiting.clone());
    let script = answers(script, status.clone(), waiting);
    let script = answers(script, callback, json!({}));
    let script = answers(script, reconnect.clone(), json!({}));
    let script = answers(script, status, connected);
    let script = answers(script, reconnect, json!({}));
    let scripts = Scripts::default();
    scripts.push(script);

    let mut session = Session::open(temp.path(), Setup::default(), scripts).await;
    session.start(&json!({"text": "Hello"})).await;
    session.terminal().await;
    let (runtime, thread) = (session.runtime.clone(), session.thread.clone());
    let sign_in = runtime.mcp_sign_in().unwrap();

    let url = soon("the page", sign_in.start(&thread, "docs")).await;
    assert_eq!(url.unwrap().as_deref(), Some("https://id.test/authorize"));
    let url = soon("no page", sign_in.start(&thread, "docs")).await;
    assert_eq!(url.unwrap(), None);
    let failed = soon("a bad reply", sign_in.start(&thread, "docs")).await;
    assert_eq!(detail(failed), "Claude couldn't start the sign-in to docs.");

    let typo = sign_in.complete(&thread, "docs", "not an address");
    let typo = soon("a typo", typo).await;
    assert_eq!(
        detail(typo),
        "That isn't an address. Paste the whole address from your browser."
    );
    // The browser hid the scheme.
    let pasted = sign_in.complete(&thread, "docs", " localhost:3/cb?code=made-up ");
    soon("the address", pasted).await.unwrap();
    // Claude's own page has finished it, so what was pasted is not looked at.
    let done = sign_in.complete(&thread, "docs", "anything");
    soon("a finished one", done).await.unwrap();
    let again = sign_in.reconnect(&thread, "docs");
    soon("the reconnect", again).await.unwrap();

    session.runtime.close().await;
    let gone = soon("after the end", sign_in.start(&thread, "docs")).await;
    assert!(matches!(
        gone,
        Err(McpSignInError::Adapter(AdapterError::SessionStopped { .. }))
    ));
}
