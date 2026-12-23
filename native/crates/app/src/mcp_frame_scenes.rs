//! A made-up app of a made-up MCP server in an answer, for pictures and tests.

use serde_json::json;
use talia_native_client::browser::stream::Seen;
use talia_native_client::mcp_frame::{App as McpApp, Shown};
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::app::html::{Place, Size, Spot};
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

/// The same, running and asking to send a long message. Its picture is one loud colour: where
/// that shows, the app may draw.
pub fn asks(app: &mut App) {
    self::app(app, false);
    let Some(main) = app.main_mut() else {
        return;
    };
    let spot = Spot {
        pane: main.pane(),
        place: Place::Conversation,
    };
    let size = Size {
        width: 600,
        scale: 1,
        dark: false,
        background: 0xff_ffff,
    };
    main.app_laid_out(spot, &shown(), size, json!({}));
    main.app_seen(spot, &shown(), true);
    let Some(number) = main.html.live.all().first().map(|live| live.number) else {
        return;
    };
    main.page_socket(number, &Seen::Open);
    main.page_socket(number, &Seen::Size(600, 320));
    if let Some(live) = main.html.live.all().first() {
        let loud = [220, 30, 160, 255].repeat(600 * 320);
        live.picture.set(600, 320, loud);
    }
    let text = "Raise the north gate by two notches.\n".repeat(12);
    let params = json!({ "role": "user", "content": [{ "type": "text", "text": text }] });
    let data = json!({ "jsonrpc": "2.0", "id": 2, "method": "ui/message", "params": params });
    let message = json!({ "type": "app", "data": data });
    main.page_socket(number, &Seen::Said(message));
}
