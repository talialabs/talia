//! A made-up app of a made-up MCP server in an answer, for pictures and tests.

use talia_native_client::mcp_frame::{App as McpApp, Shown};
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes;

pub const ATTACHMENT: &str = "scene-0f8fad5b-d9cb-469f-a165-70867728950e-html";

fn shown() -> Shown {
    Shown {
        app: McpApp {
            attachment: ATTACHMENT.to_owned(),
            server: "harbour".to_owned(),
            tool: "tides".to_owned(),
            uri: "ui://harbour/tides".to_owned(),
            csp: None,
            border: None,
        },
        thread: "scene".to_owned(),
        item: "call".to_owned(),
    }
}

/// A conversation with an app in it, not yet run.
pub fn app(app: &mut App, dark: bool) {
    let items = vec![
        scenes::user("ask", "r1", "When is high water?"),
        scenes::answer("lead", "r1", "The tide table app has it:"),
        scenes::item(
            "mcp-app:call",
            "r1",
            Status::Done,
            Kind::App(Box::new(shown())),
        ),
        scenes::answer("after", "r1", "High water is at noon."),
    ];
    let thread = scenes::thread_of(items, &[("r1", RunStatus::Completed)]);
    scenes::show(app, dark, thread);
}
