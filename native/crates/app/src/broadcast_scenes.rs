//! Made-up data for pictures of broadcast mode: an address or a key in a message, in the sidebar,
//! in the terminal and in the message field. The switch is on in `broadcast` and off in
//! `broadcast-off`.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::thread::{Kind, RunStatus, Status, ToolKind};

use crate::app::right::Surface;
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::scenes::{self, Scene};
use crate::{access_scenes, broadcast_view, labs_view, terminal_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("broadcast", |app| scene(app, false, true)),
    ("broadcast-dark", |app| scene(app, true, true)),
    ("broadcast-off", |app| scene(app, false, false)),
    ("broadcast-steps", steps),
    ("settings-labs", |app| warning(app, false)),
    ("settings-labs-dark", |app| warning(app, true)),
    ("broadcast-labs", |app| labs(app, false)),
    ("broadcast-labs-dark", |app| labs(app, true)),
    ("broadcast-access", |app| access(app, false)),
    ("broadcast-access-dark", |app| access(app, true)),
];

pub(crate) const ASKED: &str = "Mail name@example.com when the server at 192.0.2.7 is up. \
Its key is sk-xxxxxxxxxxxxxxxx and it costs $12.50 a month.";

fn scene(app: &mut App, dark: bool, on: bool) {
    let items = vec![
        scenes::user("ask", "r1", ASKED),
        scenes::answer(
            "answer",
            "r1",
            "I will write to **name**@example.com.\n\n\
- Then ask ops@example.com.\n\n\
| Server | Address |\n| --- | --- |\n| Lamp | 198.51.100.4 |\n\n\
```sh\nping 203.0.113.9\n```\n\n```diff\n+ping 203.0.113.10\n```",
        ),
    ];
    let thread = scenes::thread_of(items, &[("r1", RunStatus::Completed)]);
    scenes::show(app, dark, thread);
    let Some(main) = app.main_mut() else { return };
    title(main);
    main.set_draft_words("Send it to name@example.com today");
    main.hear_terminals(&json!({"type": "snapshot", "terminals": []}));
    main.open_surface(Surface::Terminal("term-1".to_owned()));
    terminal_scenes::shell(main, "term-1", "$ ping 192.0.2.7\r\n$ ");
    main.keep_preference(broadcast_view::ON, json!(on));
}

/// An unfolded group of steps, each of which names a server.
fn steps(app: &mut App) {
    let mut items = vec![scenes::user("ask", "r1", "Are the lamps awake?")];
    items.extend((0..14).map(|lamp| {
        let asked = format!("ping 192.0.2.7 -c {lamp}");
        let ping = scenes::tool(ToolKind::Command, "Ran command", &asked);
        let id = format!("step-{lamp}");
        scenes::item(&id, "r1", Status::Done, Kind::Tool(ping))
    }));
    items.push(scenes::answer("done", "r1", "All of them are."));
    let thread = scenes::thread_of(items, &[("r1", RunStatus::Running)]);
    scenes::show(app, false, thread);
    let Some(main) = app.main_mut() else { return };
    main.toggle("group:step-0");
    main.keep_preference(broadcast_view::ON, json!(true));
}

/// The page Labs before it was ever read.
fn warning(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::Labs);
    }
}

/// The switch on the page Labs.
fn labs(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.keep_preference(labs_view::ACCEPTED, json!(true));
    main.keep_preference(broadcast_view::ON, json!(true));
    main.open_settings(Page::Labs);
}

/// Who may connect, with a link just made opened: its code, link and QR code are not shown.
fn access(app: &mut App, dark: bool) {
    access_scenes::page(app, dark, "https://box.example.ts.net");
    let Some(main) = app.main_mut() else { return };
    main.toggle_share("made");
    main.keep_preference(broadcast_view::ON, json!(true));
}

/// A thread whose title has an address.
fn title(main: &mut Main) {
    let mut shell = (*main.view.shell).clone();
    let mut threads = shell.threads.iter_mut();
    if let Some(row) = threads.find(|row| row.title == "Lamp schedule for the winter") {
        Arc::make_mut(row).title = "Invite name@example.com".to_owned();
    }
    main.view.shell = Arc::new(shell);
}
