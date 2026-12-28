//! A made-up app of a made-up MCP server in an answer, for pictures and tests.

use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::mcp_frame::{App as McpApp, Shown};
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::html::{Place, Size, Spot};
use crate::app::{App, Main};
use crate::browser_settings_scenes::without_sandbox;
use crate::scenes;
use crate::web_engine::mcp::Said;
use crate::web_engine::scripted::{Page, Scripted};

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
            copies: false,
        },
        thread: "scene".to_owned(),
        item: "call".to_owned(),
        side: None,
    }
}

const ASIDE: &str = "aside";

/// The app, running and filling the window.
pub fn full(app: &mut App) {
    let Some(page) = running(app, false) else {
        return;
    };
    let Some(main) = app.main_mut() else {
        return;
    };
    page.says.borrow_mut().push(Said::Pressed);
    says(main, &page, 1, "ui/initialize", json!({}));
    let params = json!({ "mode": "fullscreen" });
    says(main, &page, 3, "ui/request-display-mode", params);
}

/// The app in a side chat that has it from its parent's history. A second side chat, `other`,
/// has the same row and is in the tab beside it.
pub fn side(app: &mut App) {
    scenes::show(app, false, scenes::thread_of(Vec::new(), &[]));
    engine(app);
    let Some(main) = app.main_mut() else {
        return;
    };
    let Some(parent) = main.thread_id().map(str::to_owned) else {
        return;
    };
    let mut view = main.view.clone();
    let shell = Arc::make_mut(&mut view.shell);
    let Some(mut row) = shell.thread(&parent).map(|row| (**row).clone()) else {
        return;
    };
    row.kin.side_chat = true;
    row.kin.parent = Some(parent);
    for (id, title) in [("other", "About the wind"), (ASIDE, "About the tides")] {
        id.clone_into(&mut row.id);
        title.clone_into(&mut row.title);
        shell.threads.push(Arc::new(row.clone()));
    }
    main.show_at_once(view);
    for id in ["other", ASIDE] {
        let items = vec![scenes::item(
            "mcp-app:call",
            "r1",
            Status::Done,
            Kind::App(Box::new(shown())),
        )];
        let mut thread = scenes::thread_of(items, &[("r1", RunStatus::Completed)]);
        id.clone_into(&mut thread.id);
        main.open_side_chat(id);
        main.hold_side_view(id, thread);
    }
}

/// A conversation with an app in it, not yet run.
pub fn app(app: &mut App, dark: bool) {
    conversation(app, dark, shown());
}

/// The same, of an app whose server declared that it writes the clipboard.
pub fn copier(app: &mut App) {
    let mut shown = shown();
    shown.app.copies = true;
    conversation(app, false, shown);
}

fn conversation(app: &mut App, dark: bool, shown: Shown) {
    let items = vec![
        scenes::user("ask", "r1", "When is high water?"),
        scenes::answer("lead", "r1", "The tide table app has it:"),
        scenes::item(
            "mcp-app:call",
            "r1",
            Status::Done,
            Kind::App(Box::new(shown)),
        ),
        scenes::answer("after", "r1", "High water is at noon."),
    ];
    let thread = scenes::thread_of(items, &[("r1", RunStatus::Completed)]);
    scenes::show(app, dark, thread);
    engine(app);
}

fn engine(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.set_web_engine(Some(Rc::new(Scripted::default())), None);
    }
}

/// Runs the app of [`app`] as if the server had drawn it. Its picture is one loud colour: where
/// that shows, the app may draw.
fn running(app: &mut App, dark: bool) -> Option<Rc<Page>> {
    running_in(app, dark, &Scripted::default())
}

/// The app on a computer whose web engine has no sandbox for it.
pub fn no_sandbox(app: &mut App, dark: bool) {
    running_in(app, dark, &without_sandbox());
}

fn running_in(app: &mut App, dark: bool, engine: &Scripted) -> Option<Rc<Page>> {
    self::app(app, dark);
    let main = app.main_mut()?;
    main.set_web_engine(Some(Rc::new(engine.clone())), None);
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
    let number = main.html.live.all().first().map(|live| live.number)?;
    main.run_live(number, "http://127.0.0.1:1/a/app.html", false, false);
    let page = engine.0.borrow().last().cloned()?;
    let loud = [220, 30, 160, 255].repeat(600 * 320);
    page.picture.set(600, 320, loud);
    page.says.borrow_mut().push(Said::Born);
    Some(page)
}

fn says(main: &mut Main, page: &Page, id: u32, method: &str, params: Value) {
    let data = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    page.says.borrow_mut().push(Said::App(data));
    main.tick_live(scenes::NOW);
}

/// The same, asking to send a short one, which can be allowed at once.
pub fn may_send(app: &mut App, dark: bool) {
    let Some(page) = running(app, dark) else {
        return;
    };
    let Some(main) = app.main_mut() else {
        return;
    };
    let text = "Raise the north gate by two notches.";
    let params = json!({ "role": "user", "content": [{ "type": "text", "text": text }] });
    says(main, &page, 2, "ui/message", params);
}

/// The same, asking to send a long message.
pub fn asks(app: &mut App) {
    let Some(page) = running(app, false) else {
        return;
    };
    let Some(main) = app.main_mut() else {
        return;
    };
    let text = "Raise the north gate by two notches.\n".repeat(12);
    let params = json!({ "role": "user", "content": [{ "type": "text", "text": text }] });
    says(main, &page, 2, "ui/message", params);
}
