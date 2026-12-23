//! An agent that needs a sign-in to an MCP server (`scenes.rs`).

use serde_json::json;
use talia_native_client::mcp_sign_in::{Asked, START};
use talia_native_client::thread::{Kind, RunStatus, Status};
use talia_native_client::{Action, Event};

use crate::app::{App, Server};
use crate::scenes::{item, show, thread_of, user};

pub(crate) fn asked(app: &mut App, dark: bool) {
    let notice = |server: &str| {
        Kind::McpSignIn(Box::new(Asked {
            thread: "t1".into(),
            provider_thread: "provider-1".into(),
            server: server.into(),
            at: 1,
        }))
    };
    let items = vec![
        user("ask", "r0", "Read yesterday's errors from the logs."),
        item("waits", "r0", Status::Done, notice("plugin:ops:logs")),
    ];
    let runs = [("r0", RunStatus::Completed)];
    show(app, dark, thread_of(items, &runs));
}

/// The dialog, once the server has named its page.
pub(crate) fn dialog(app: &mut App, dark: bool) {
    asked(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.begin_mcp_sign_in("waits");
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == START => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let page = "https://auth.tides.example/authorize?client_id=c&state=s";
        let answer = Ok(json!({"authorizationUrl": page, "signedInAt": null}));
        main.heard(Event::Answered { number, answer });
    }
}
