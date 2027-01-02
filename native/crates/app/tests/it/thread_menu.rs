//! The remaining entries of a thread's menu: new title, copying, a new thread on its branch, the
//! move to another project, "Auto-settle behavior".

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Main};
use talia_native::usage_scenes::sessions_asked;
use talia_native_client::attached::File;
use talia_native_client::shell::{ThreadRow, ThreadState};
use talia_native_client::thread_groups::Member;
use talia_native_client::thread_menu::Retitled;
use talia_native_client::threads::Mode;
use talia_native_client::{Action, Call, Event, Refusal};
use talia_native_testing::{Home, call};

use crate::server::until;
use crate::threads::{
    asked, choose, on_a_real_server, right_click, row_of, wait_out_a_double_click,
};
use crate::window::{actions, main_of, toast, toasted};
use crate::{FRAME, enter, scene, settle};

fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let (number, _) = asked(runtime, method).expect(method);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn refusal(text: &str) -> Refusal {
    Refusal {
        tag: String::new(),
        text: text.into(),
    }
}

/// The commands that were sent, without their ids.
fn commands(runtime: &Runtime<App>) -> Vec<Value> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.payload["type"] != "thread.visit" => {
            let mut payload = call.payload.clone();
            payload.as_object_mut()?.remove("commandId");
            payload["type"].is_string().then_some(payload)
        }
        _ => None,
    });
    calls.collect()
}

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<Call> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == method => Some(call.clone()),
        _ => None,
    });
    calls.collect()
}

/// The entries of the open menu, with those that cannot be pressed in brackets.
fn entries(runtime: &Runtime<App>) -> Vec<String> {
    let found = runtime.elements().into_iter().filter_map(|one| {
        let entry = one.role.starts_with("menuitem");
        let name = entry.then_some(one.accessible_name).flatten()?;
        Some(if one.disabled {
            format!("({name})")
        } else {
            name
        })
    });
    found.collect()
}

/// Presses the choice of the open list that says `words`.
fn pick(runtime: &mut Runtime<App>, words: &str) {
    let found = runtime.elements().into_iter().find_map(|one| {
        let entry = one.role == "menuitemradio" && one.accessible_name.as_deref() == Some(words);
        entry.then_some(one.path)
    });
    runtime.click(&found.unwrap_or_else(|| panic!("no choice {words}")));
    settle(runtime);
}

/// Changes a row as the list of the server would.
fn row_is(
    runtime: &mut Runtime<App>,
    thread: &'static str,
    change: impl Fn(&mut ThreadRow) + 'static,
) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for row in shell.threads.iter_mut().filter(|row| row.id == thread) {
            let mut changed = (**row).clone();
            change(&mut changed);
            *row = Arc::new(changed);
        }
        let mut view = main.view.clone();
        view.shell = Arc::new(shell);
        main.show_at_once(view);
    });
    runtime.frame(FRAME);
    settle(runtime);
}

/// A server that offers everything, and `t1` as a thread that can be moved.
fn offered() -> Runtime<App> {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        for name in [
            "threadTitleRegeneration",
            "threadAutoSettleOptOut",
            "threadWorkspaceMoves",
        ] {
            config["environment"]["capabilities"][name] = json!(true);
        }
        main.set_config(&config);
        main.origin = "http://127.0.0.1:3773".into();
        main.quotes.environment = "env-1".into();
    });
    row_is(&mut runtime, "t1", |row| {
        row.menu.movable = true;
        row.branch = Some("feat/fog-signal".into());
    });
    runtime
}

/// Presses the shown title.
fn open(runtime: &mut Runtime<App>) {
    crate::threads::wait_out_a_double_click(runtime);
    runtime.click("tab");
    settle(runtime);
}

#[test]
fn the_menu_under_the_title_has_the_web_apps_entries() {
    let mut runtime = offered();
    open(&mut runtime);
    assert_eq!(
        entries(&runtime),
        [
            // What is done with the tab comes first.
            "Split right",
            "Split down",
            "Close",
            "New thread on feat/fog-signal",
            "Pin thread",
            "Settle thread",
            "Snooze",
            "Rename thread",
            "Regenerate title",
            "Move to project…",
            "Auto-settle behavior",
            "Copy link",
            "Copy other",
            "Project settings",
            "Archive thread",
            "Delete"
        ]
    );
    // What runs cannot be moved or archived.
    runtime.key(KeyEvent::from(Key::Escape));
    row_is(&mut runtime, "t1", |row| row.can_archive = false);
    open(&mut runtime);
    let shown = entries(&runtime);
    assert!(
        shown.contains(&"(Move to project…)".to_owned()),
        "{shown:?}"
    );
    assert!(shown.contains(&"(Archive thread)".to_owned()), "{shown:?}");
    // A right click opens the same menu where it was.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(entries(&runtime).is_empty());
    let (x, y) = runtime.find("tab").expect("the title");
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(&mut runtime);
    assert_eq!(entries(&runtime).len(), 16);
}

#[test]
fn the_menu_of_another_tab_acts_on_its_thread() {
    let mut runtime = offered();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_to_side("t2");
    });
    settle(&mut runtime);
    row_is(&mut runtime, "t1", |row| {
        row.branch = Some("feat/fog-signal".into());
    });
    let other = runtime.elements().into_iter().find(|one| {
        one.role == "tab" && one.accessible_name.as_deref() == Some("Fog signal starts too late")
    });
    let [x, y, w, h] = other.expect("its tab").rect;
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    let shown = entries(&runtime);
    let of_the_tab = ["Split right", "Split down", "Fill the window", "Close"];
    assert_eq!(shown[..4], of_the_tab, "{shown:?}");
    assert!(shown.contains(&"Settle thread".to_owned()), "{shown:?}");
    choose(&mut runtime, "Rename thread");
    // Its tab is shown, and the field stands in it.
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert!(runtime.find("title-rename").is_some());
}

#[test]
fn what_the_menu_copies_is_the_threads() {
    let mut runtime = offered();
    let copy = |runtime: &mut Runtime<App>, words: &str| {
        open(runtime);
        if words != "Copy link" {
            choose(runtime, "Copy other");
        }
        choose(runtime, words);
        runtime.take_copy_request().map(|write| write.to_string())
    };
    assert_eq!(copy(&mut runtime, "Thread ID").as_deref(), Some("t1"));
    assert_eq!(
        copy(&mut runtime, "Branch").as_deref(),
        Some("feat/fog-signal")
    );
    row_is(&mut runtime, "t1", |row| row.cwd = "/work/lamp".into());
    assert_eq!(copy(&mut runtime, "Path").as_deref(), Some("/work/lamp"));
    assert_eq!(
        copy(&mut runtime, "Copy link").as_deref(),
        Some("http://127.0.0.1:3773/threads/env-1/t1")
    );
    assert!(entries(&runtime).is_empty());
}

#[test]
fn a_title_is_asked_for_once_and_how_it_ended_is_said() {
    let mut runtime = offered();
    open(&mut runtime);
    choose(&mut runtime, "Regenerate title");
    assert_eq!(
        commands(&runtime),
        [json!({"type": "thread.metadata.update", "threadId": "t1", "regenerateTitle": true})]
    );
    // Not twice while the server has not answered, in either menu.
    open(&mut runtime);
    assert!(entries(&runtime).contains(&"(Regenerating…)".to_owned()));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    right_click(&mut runtime, "t1");
    let shown = entries(&runtime);
    assert!(shown.contains(&"(Regenerating…)".to_owned()), "{shown:?}");
    runtime.key(KeyEvent::from(Key::Escape));
    answer(
        &mut runtime,
        "orchestration.dispatchCommand",
        Err(refusal("Busy.")),
    );
    assert_eq!(
        toasted(&runtime),
        toast("Failed to regenerate thread title", "Busy.")
    );

    // Asked again, the server takes it and later says that the title stays.
    open(&mut runtime);
    choose(&mut runtime, "Regenerate title");
    let request = asked(&runtime, "orchestration.dispatchCommand").expect("a command");
    let request = request.1.payload["commandId"]
        .as_str()
        .expect("an id")
        .to_owned();
    answer(&mut runtime, "orchestration.dispatchCommand", Ok(json!({})));
    row_is(&mut runtime, "t1", move |row| {
        row.menu.retitled = Some(Retitled {
            request: request.clone(),
            status: "unchanged".into(),
            message: None,
        });
    });
    assert_eq!(
        toasted(&runtime),
        toast("Title kept", "The current title already fits this thread.")
    );
}

#[test]
fn auto_settle_is_set_and_a_refusal_is_said() {
    let mut runtime = offered();
    open(&mut runtime);
    choose(&mut runtime, "Auto-settle behavior");
    assert!(entries(&runtime).ends_with(&["Follow settings".to_owned(), "Never".to_owned()]));
    pick(&mut runtime, "Never");
    // Nothing of the menu stays, not the tab's own entries either.
    assert!(entries(&runtime).is_empty(), "{:?}", entries(&runtime));
    assert_eq!(
        commands(&runtime),
        [json!({"type": "thread.auto-settle.set", "threadId": "t1", "enabled": false})]
    );
    answer(
        &mut runtime,
        "orchestration.dispatchCommand",
        Err(refusal("No.")),
    );
    assert_eq!(
        toasted(&runtime),
        toast("Failed to update auto-settle", "No.")
    );
}

#[test]
fn a_new_thread_takes_the_branch_and_worktree() {
    let mut runtime = offered();
    row_is(&mut runtime, "t1", |row| {
        row.worktree = true;
        row.cwd = "/work/fog".into();
    });
    open(&mut runtime);
    choose(&mut runtime, "New thread on feat/fog-signal");
    let main = main_of(&runtime);
    let draft = main.new_draft().expect("a new thread");
    assert_eq!(draft.row.project_id, "p1");
    assert_eq!(draft.held(), Some("/work/fog"));
    assert!(!draft.from_origin());
    assert_eq!(draft.row.cwd, "/work/fog");
    assert_eq!(draft.mode(), Mode::Checkout);
    // The next new thread is not that one: what is asked then is not for this worktree.
    let held = draft.row.id.clone();
    let main = runtime.state.main_mut().expect("the main screen");
    main.new_thread_in("p1");
    let draft = main.new_draft().expect("a new thread");
    assert_ne!(draft.row.id, held);
    assert_eq!(draft.held(), None);
}

#[test]
fn a_thread_is_moved_from_its_dialog_and_not_twice() {
    let mut runtime = offered();
    open(&mut runtime);
    choose(&mut runtime, "Move to project…");
    assert!(runtime.find("move-dialog").is_some());
    // Its own project is not listed; the other one and "No project" are.
    assert!(runtime.find("move-p1").is_none());
    assert!(runtime.find("move-p2").is_some());
    assert!(runtime.find("move-none").is_some());
    // The search narrows it, and Escape empties it before it closes the dialog.
    enter(&mut runtime, "zzz");
    settle(&mut runtime);
    assert!(runtime.find("move-empty").is_some());
    assert!(calls(&runtime, "threads.moveWorkspace").is_empty());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("move-p2").is_some());
    runtime.click("move-p2");
    runtime.click("move-confirm");
    settle(&mut runtime);
    runtime.click("move-confirm");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    let sent = calls(&runtime, "threads.moveWorkspace");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].payload,
        json!({"threadId": "t1", "target": {"type": "project", "projectId": "p2"}})
    );
    assert!(runtime.find("move-dialog").is_some());
    answer(
        &mut runtime,
        "threads.moveWorkspace",
        Err(refusal("It is busy.")),
    );
    let said = runtime.find("move-dialog-error").is_some();
    assert!(said);
    runtime.click("move-confirm");
    settle(&mut runtime);
    answer(&mut runtime, "threads.moveWorkspace", Ok(json!({})));
    assert!(runtime.find("move-dialog").is_none());
    assert_eq!(toasted(&runtime), toast("Thread workspace updated", ""));
}

#[test]
fn a_rows_menu_moves_a_thread_too_and_the_title_is_written_over() {
    let mut runtime = offered();
    right_click(&mut runtime, "t1");
    choose(&mut runtime, "Move to project…");
    assert!(runtime.find("move-dialog").is_some());
    runtime.click("move-cancel");
    settle(&mut runtime);
    assert!(runtime.find("move-dialog").is_none());

    open(&mut runtime);
    choose(&mut runtime, "Rename thread");
    enter(&mut runtime, "Winter lamps");
    settle(&mut runtime);
    assert_eq!(
        commands(&runtime).last(),
        Some(&json!({"type": "thread.metadata.update", "threadId": "t1", "title": "Winter lamps"}))
    );
    assert!(runtime.find("title-rename").is_none());

    // Leaving the field keeps what was written.
    open(&mut runtime);
    choose(&mut runtime, "Rename thread");
    runtime.key(KeyEvent::from(Key::Text("Oil".into())));
    runtime.key(KeyEvent::from(Key::Tab));
    settle(&mut runtime);
    assert_eq!(
        commands(&runtime).last(),
        Some(&json!({"type": "thread.metadata.update", "threadId": "t1", "title": "Oil"}))
    );
    assert!(runtime.find("title-rename").is_none());
}

/// [`offered`], on a server that finds in threads and has groups, with `t2` in one.
fn finds_and_groups() -> Runtime<App> {
    let mut runtime = offered();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["threadFind"] = json!(true);
        config["settings"]["threadGroupsEnabled"] = json!(true);
        main.set_config(&config);
    });
    row_is(&mut runtime, "t2", |row| {
        row.group = Some(Arc::new(Member::sample("quay", "Quay")));
    });
    runtime
}

#[test]
fn find_and_the_groups_are_in_the_menu_under_the_title() {
    let mut runtime = finds_and_groups();
    open(&mut runtime);
    let shown = entries(&runtime);
    for entry in ["Find in thread", "Add to group"] {
        assert!(shown.contains(&entry.to_owned()), "{shown:?}");
    }
    choose(&mut runtime, "Find in thread");
    assert!(runtime.find("thread-find").is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    open(&mut runtime);
    choose(&mut runtime, "Add to group");
    choose(&mut runtime, "Quay");
    let sent = commands(&runtime);
    let set = sent.last().expect("a command");
    assert_eq!(
        (&set["type"], &set["threadId"], &set["group"]["id"]),
        (&json!("thread.group.set"), &json!("t1"), &json!("quay"))
    );
}

#[test]
fn a_session_that_only_reads_is_shown_what_it_may_not_press() {
    let mut runtime = finds_and_groups();
    open(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let session = json!({"authenticated": true, "scopes": ["orchestration:read"]});
        for number in sessions_asked(main) {
            let file = Ok(File {
                bytes: session.to_string().into_bytes().into(),
                decoded: None,
            });
            main.heard(Event::Fetched { number, file });
        }
    });
    settle(&mut runtime);
    let shown = entries(&runtime);
    for entry in [
        "Find in thread",
        "Copy link",
        "(Pin thread)",
        "(Snooze)",
        "(Add to group…)",
        "(Rename thread)",
        "(Regenerate title)",
        "(Delete)",
    ] {
        assert!(shown.contains(&entry.to_owned()), "{entry}: {shown:?}");
    }
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    right_click(&mut runtime, "t1");
    let shown = entries(&runtime);
    assert!(
        shown.contains(&"(Delete…)".to_owned()) || shown.contains(&"(Delete)".to_owned()),
        "{shown:?}"
    );
    assert!(
        shown.iter().any(|one| one.starts_with("(Settle")),
        "{shown:?}"
    );
}

#[test]
fn a_title_left_for_elsewhere_is_saved_once_and_escape_drops_it() {
    let mut runtime = offered();
    let type_over = |runtime: &mut Runtime<App>, in_the_list: bool, words: &str| {
        if in_the_list {
            right_click(runtime, "t1");
            choose(runtime, "Rename…");
        } else {
            open(runtime);
            choose(runtime, "Rename thread");
        }
        for letter in words.chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        settle(runtime);
    };
    let press_elsewhere = |runtime: &mut Runtime<App>| {
        runtime.click("message");
        settle(runtime);
    };
    let sent =
        |title: &str| json!({"type": "thread.metadata.update", "threadId": "t1", "title": title});
    let mut wanted = Vec::new();
    for (in_the_list, field, title) in [
        (false, "title-rename", "Winter lamps"),
        (true, "rename", "Summer lamps"),
    ] {
        type_over(&mut runtime, in_the_list, title);
        assert_eq!(commands(&runtime), wanted);
        press_elsewhere(&mut runtime);
        wanted.push(sent(title));
        assert_eq!(commands(&runtime), wanted);
        assert!(runtime.find(field).is_none());
        // Dropped, also when the field then goes away.
        type_over(&mut runtime, in_the_list, "Spring");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(runtime.find(field).is_none());
        press_elsewhere(&mut runtime);
        assert_eq!(commands(&runtime), wanted);
    }
    // Leaving the window leaves the field too: what is typed by then is the title.
    type_over(&mut runtime, false, "Half a ti");
    runtime.window_focus(false);
    settle(&mut runtime);
    wanted.push(sent("Half a ti"));
    assert_eq!(commands(&runtime), wanted);
}

#[test]
fn a_thread_without_a_project_is_turned_into_one() {
    let mut runtime = offered();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["threadProjectFromScratch"] = json!(true);
        config["scratchWorkspaceRoot"] = json!("/work/lighthouse");
        main.set_config(&config);
    });
    row_is(&mut runtime, "t1", |row| row.worktree = true);
    open(&mut runtime);
    choose(&mut runtime, "Turn into project");
    let sent = calls(&runtime, "projects.createFromThread");
    assert_eq!(sent[0].payload, json!({"threadId": "t1"}));
    answer(
        &mut runtime,
        "projects.createFromThread",
        Err(refusal("Full.")),
    );
    assert_eq!(
        toasted(&runtime),
        toast("Could not turn thread into a project", "Full.")
    );
    // Both in one list in the menu of the row.
    right_click(&mut runtime, "t1");
    choose(&mut runtime, "Organize");
    choose(&mut runtime, "Turn into project");
    answer(&mut runtime, "projects.createFromThread", Ok(json!({})));
    assert_eq!(
        toasted(&runtime),
        toast("Project created", "Fog signal starts too late")
    );
}

#[test]
fn the_menu_under_the_title_works_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server, session) = on_a_real_server(&tokio, &home);
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    until(&mut runtime, "what to run it with", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.selection().is_some_and(|one| !one.model.is_empty()))
    });
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "a finished turn", |runtime| {
        let row = runtime.state.main().and_then(Main::thread_row);
        row.is_some_and(|row| {
            row.can_archive && row.state == ThreadState::Completed || row.can_mark_unread
        })
    });
    let id = row(&runtime).expect("the thread").id.clone();

    // Only now, so that the thread cannot have started in it.
    let quay = home.path().join("quay");
    std::fs::create_dir_all(&quay).expect("a folder");
    tokio.block_on(async {
        let project = json!({
            "type": "project.create", "commandId": "command-quay",
            "projectId": "project-quay", "title": "Quay",
            "workspaceRoot": quay.display().to_string(),
        });
        call(&session, "projects.mutate", &project).await;
    });
    until(&mut runtime, "the other project", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        let mut projects = main.view.shell.projects.iter();
        projects.any(|project| project.id == "project-quay")
    });

    open(&mut runtime);
    choose(&mut runtime, "Auto-settle behavior");
    pick(&mut runtime, "Never");
    until(&mut runtime, "a thread that never settles", |runtime| {
        row(runtime).is_some_and(|row| row.menu.never_settles)
    });

    open(&mut runtime);
    choose(&mut runtime, "Regenerate title");
    until(&mut runtime, "how the title ended", |runtime| {
        row(runtime).is_some_and(|row| row.menu.retitled.is_some() && !row.retitling)
    });

    open(&mut runtime);
    choose(&mut runtime, "Move to project…");
    runtime.click("move-project-quay");
    runtime.click("move-confirm");
    until(&mut runtime, "the thread in the other project", |runtime| {
        row(runtime).is_some_and(|row| row.project_id == "project-quay")
    });
    assert_eq!(row(&runtime).map(|row| row.id.clone()), Some(id));
    drop(runtime);
    tokio.block_on(server.kill());
}

fn row(runtime: &Runtime<App>) -> Option<&ThreadRow> {
    runtime.state.main().and_then(Main::thread_row)
}

/// Presses the row of a thread, without waiting for anything.
fn press_row(runtime: &mut Runtime<App>, thread: &str) {
    let [x, y, w, h] = row_of(runtime, thread);
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    runtime.frame(FRAME);
}

#[test]
fn a_row_is_renamed_by_a_double_press_and_by_f2() {
    let mut runtime = offered();
    let renames = |runtime: &Runtime<App>| runtime.find("rename").is_some();
    let f2 = |runtime: &mut Runtime<App>| {
        runtime.key(KeyEvent::from(Key::Function(2)));
        settle(runtime);
    };
    let drop_it = |runtime: &mut Runtime<App>| {
        runtime.key(KeyEvent::from(Key::Escape));
        wait_out_a_double_click(runtime);
    };
    let sent = |thread: &str, title: &str| json!({"type": "thread.metadata.update", "threadId": thread, "title": title});

    // Two presses open the thread and make its title a field, which has the keyboard.
    wait_out_a_double_click(&mut runtime);
    press_row(&mut runtime, "t4");
    assert!(!renames(&runtime));
    press_row(&mut runtime, "t4");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert!(renames(&runtime));
    enter(&mut runtime, "Winter lamps");
    settle(&mut runtime);
    assert_eq!(commands(&runtime), [sent("t4", "Winter lamps")]);
    assert!(!renames(&runtime));

    // F2 on the row that has the keyboard, of a thread that stays closed.
    runtime.update(|_, tx| tx.focus_when_shown_in("t5", "card", true));
    settle(&mut runtime);
    f2(&mut runtime);
    assert!(renames(&runtime));
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    drop_it(&mut runtime);
    assert!(!renames(&runtime));

    // A press opens a thread and leaves the keyboard in the message field: F2 is nothing there.
    press_row(&mut runtime, "t5");
    wait_out_a_double_click(&mut runtime);
    f2(&mut runtime);
    assert!(!renames(&runtime));
    // Pressed once more, the open row takes F2 as the next key.
    press_row(&mut runtime, "t5");
    wait_out_a_double_click(&mut runtime);
    f2(&mut runtime);
    assert!(renames(&runtime));
    drop_it(&mut runtime);
    // Not after another key.
    press_row(&mut runtime, "t5");
    wait_out_a_double_click(&mut runtime);
    runtime.key(KeyEvent::from(Key::Text("a".into())));
    f2(&mut runtime);
    assert!(!renames(&runtime));
    assert_eq!(commands(&runtime), [sent("t4", "Winter lamps")]);
}
