//! Scenes of starting a thread, with invented data.

use std::sync::Arc;

use rune::PointerPress;
use serde_json::{Value, json};
use talia_native_client::shell::ThreadState;
use talia_native_client::thread::Kind;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::{Action, Event, News};

use crate::app::threads::menu::Submenu;
use crate::app::{App, Main, Server};
use crate::scenes::tools;

/// The menu of a row, and a pinned row.
pub(crate) fn row_menu(app: &mut App, dark: bool) {
    menu_of(app, dark, "t4");
}

/// The menu opens where the thread's row is.
fn menu_of(app: &mut App, dark: bool, thread: &str) {
    tools(app, dark);
    let now = app.now;
    let Some(main) = app.main_mut() else { return };
    let mut shell = (*main.view.shell).clone();
    if let Some(row) = shell.threads.first_mut() {
        Arc::make_mut(row).pinned = true;
    }
    main.view.shell = Arc::new(shell);
    main.open_row_menu(thread, PointerPress { x: 120.0, y: 290.0 }, now);
}

/// The snoozed shelf, open, with a thread on it.
pub(crate) fn snoozed_shelf(app: &mut App, dark: bool) {
    tools(app, dark);
    put_to_sleep(app);
}

/// The finished thread goes to the shelf, which is opened.
fn put_to_sleep(app: &mut App) {
    let now = app.now;
    // By the real clock the snooze would be over before the window is drawn.
    app.stop_time(now);
    let Some(main) = app.main_mut() else { return };
    let mut shell = (*main.view.shell).clone();
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t4") {
        let asleep = (**row).clone().snoozed(now + 3 * 60 * 60_000);
        *row = Arc::new(asleep);
    }
    main.view.shell = Arc::new(shell);
    main.snoozed_open = Some(true);
}

/// A thread on the snoozed shelf, and the times of "Snooze" beside the menu of another.
pub(crate) fn snooze(app: &mut App, dark: bool) {
    // Not the thread that goes to the shelf: the one that moves up into its place.
    menu_of(app, dark, "t5");
    put_to_sleep(app);
    if let Some(main) = app.main_mut() {
        main.show_submenu(Submenu::Snooze, true);
    }
}

/// A row with its buttons, and the times its clock opens.
pub(crate) fn row_buttons(app: &mut App, dark: bool) {
    tools(app, dark);
    let now = app.now;
    let Some(main) = app.main_mut() else { return };
    main.open_snooze_menu("t4", (232.0, 282.0), now);
}

/// "Custom…" of those times.
pub(crate) fn custom_snooze(app: &mut App, dark: bool) {
    tools(app, dark);
    let now = app.now;
    let Some(main) = app.main_mut() else { return };
    main.open_snooze_form("t4", now);
}

/// The question before a thread is deleted.
pub(crate) fn delete(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.row_action("t3", RowAction::Delete);
}

/// A new worktree on its way: the first message, and how far the folder is.
pub(crate) fn setup(app: &mut App, dark: bool, failed: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    let mut shell = (*view.shell).clone();
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        let row = Arc::make_mut(row);
        row.worktree = true;
        row.state = ThreadState::Starting;
    }
    view.shell = Arc::new(shell);
    if let Some(thread) = &view.thread {
        let mut thread = (**thread).clone();
        let sent = thread
            .items
            .iter()
            .filter(|item| matches!(item.kind, Kind::User { .. }));
        thread.items = sent.take(1).map(Arc::clone).collect();
        thread.runs = Arc::default();
        view.thread = Some(Arc::new(thread));
    }
    main.show_at_once(view);
    hear(main, "subscribeWorktreeSetup", &snapshot(failed));
    if let Some(main) = app.main_mut()
        && failed
    {
        main.toggle_setup("setup-script");
    }
}

/// One value of the newest stream of this kind, as the server would send it.
fn hear(main: &mut Main, method: &str, value: &Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        let news = News::Values(vec![value.clone()]);
        main.heard(Event::Streamed { number, news });
    }
}

fn snapshot(failed: bool) -> Value {
    // Seconds (under a minute) before the scenes' `NOW`, 2026-12-21T12:00:00Z.
    let ago = |seconds: u32| format!("2026-12-21T11:59:{:02}Z", 60 - seconds);
    let stage = |id: &str, status: &str, started: u32, ended: Option<u32>| {
        let tail: &[&str] = match (id, failed) {
            ("setup-script", true) => &["Lockfile is out of date", "ERR_PNPM_OUTDATED_LOCKFILE"],
            ("setup-script", false) => &["Resolving packages"],
            _ => &[],
        };
        json!({"id": id, "status": status, "startedAt": ago(started),
            "endedAt": ended.map(ago), "percent": null, "detail": null, "tail": tail})
    };
    json!({"threadId": "t1", "phase": if failed { "failed" } else { "running" },
        "startedAt": ago(14), "endedAt": failed.then(|| ago(2)),
        "branch": "talia/fog-signal", "baseRef": "main", "worktreePath": null,
        "setupScript": {"name": "Install", "command": "pnpm install --frozen-lockfile",
            "terminalId": "setup"},
        "stages": [
            stage("fetch", "done", 14, Some(12)),
            stage("checkout", "done", 12, Some(11)),
            stage("setup-script", if failed { "failed" } else { "running" }, 11,
                failed.then_some(2)),
        ],
        "error": failed.then_some("Setup script exited with 1."), "sequence": 1})
}
