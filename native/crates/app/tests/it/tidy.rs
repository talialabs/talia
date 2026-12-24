//! Tidying the thread list: selecting several, ordering by hand, undo, its width, the filter by machine.

use std::path::Path;
use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, PhysicalInput, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::shell::ShellFold;
use talia_native_client::thread_menu::Retitled;
use talia_native_client::wire::ShellItem;
use talia_native_client::{Action, Call, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::Home;

use crate::machines::open;
use crate::one_list::{pair_both, serve, started};
use crate::server::until;
use crate::threads::{choose, right_click, wait_out_a_double_click};
use crate::window::{actions, main_of};
use crate::{FRAME, scene, settle};

const CTRL: Mods = Mods {
    cmd: true,
    shift: false,
    ctrl: false,
    alt: false,
    logo: false,
};
pub(crate) const SHIFT: Mods = Mods {
    cmd: false,
    shift: true,
    ctrl: false,
    alt: false,
    logo: false,
};

pub(crate) fn click_holding(runtime: &mut Runtime<App>, key: &str, mods: Mods) {
    runtime.physical_input(PhysicalInput::Modifiers(mods));
    runtime.click(key);
    runtime.physical_input(PhysicalInput::Modifiers(Mods::default()));
    settle(runtime);
}

pub(crate) fn pick(runtime: &mut Runtime<App>, thread: &str) {
    click_holding(runtime, &format!("{thread}/card"), CTRL);
}

pub(crate) fn picked(runtime: &Runtime<App>) -> Vec<String> {
    let all = main_of(runtime).picked().into_iter();
    let mut all: Vec<String> = all.map(|one| one.thread).collect();
    all.sort();
    all
}

/// The commands sent so far, with the numbers their answers go by.
pub(crate) fn sent(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let mut all = Vec::new();
    for action in actions(runtime) {
        if let Action::Call { number, call } = action
            && call.payload["type"] != "thread.visit"
            && call.payload["type"].is_string()
        {
            let mut payload = call.payload.clone();
            if let Some(payload) = payload.as_object_mut() {
                payload.remove("commandId");
            }
            all.push((*number, payload));
        }
    }
    all
}

pub(crate) fn commands(runtime: &Runtime<App>) -> Vec<Value> {
    sent(runtime).into_iter().map(|(_, value)| value).collect()
}

pub(crate) fn command(kind: &str, thread: &str) -> Value {
    json!({"type": kind, "threadId": thread})
}

/// Answers the command for `thread`: well, or with these words.
pub(crate) fn answer_for(runtime: &mut Runtime<App>, thread: &str, refused: Option<&str>) {
    let all = sent(runtime);
    let found = all
        .iter()
        .rev()
        .find(|(_, value)| value["threadId"] == thread);
    let number = found.expect(thread).0;
    let answer = match refused {
        Some(words) => Err(Refusal {
            tag: String::new(),
            text: words.to_owned(),
        }),
        None => Ok(json!({})),
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

pub(crate) fn entries(runtime: &Runtime<App>) -> Vec<String> {
    let mut all = Vec::new();
    for one in runtime.elements() {
        if one.role == "menuitem"
            && let Some(name) = &one.accessible_name
        {
            all.push(name.to_string());
        }
    }
    all
}

pub(crate) fn toasts(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let all = main_of(runtime).notices_said().into_iter();
    all.map(|(_, title, text)| (title, text.unwrap_or_default()))
        .collect()
}

#[test]
fn three_selected_threads_are_settled_at_once() {
    let mut runtime = scene("several");
    // The open thread is what a selection starts from.
    pick(&mut runtime, "t3");
    assert_eq!(picked(&runtime), ["t2", "t3"]);
    pick(&mut runtime, "t4");
    assert_eq!(picked(&runtime), ["t2", "t3", "t4"]);
    assert!(commands(&runtime).is_empty(), "selecting does nothing else");
    assert_eq!(main_of(&runtime).thread_id(), Some("t2"));

    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Settle (3)");
    assert_eq!(
        commands(&runtime),
        ["t2", "t3", "t4"].map(|thread| command("thread.settle", thread))
    );
    assert!(picked(&runtime).is_empty());
    // The open thread leaves the list: on to the next that stays, not to one that leaves too.
    for thread in ["t2", "t3", "t4"] {
        answer_for(&mut runtime, thread, None);
    }
    assert_eq!(main_of(&runtime).thread_id(), Some("t5"));

    // One "Undo" brings all three back.
    let before = commands(&runtime).len();
    undo_key(&mut runtime);
    let undone = commands(&runtime).split_off(before);
    let what: Vec<(&Value, &Value)> = { undone.iter() }
        .map(|one| (&one["type"], &one["threadId"]))
        .collect();
    let back = json!("thread.unsettle");
    let threads = ["t2", "t3", "t4"].map(Value::from);
    assert_eq!(what, threads.each_ref().map(|thread| (&back, thread)));
}

/// ⌘Z on a Mac and Ctrl+Z elsewhere.
fn undo_key(runtime: &mut Runtime<App>) {
    let mac = cfg!(target_os = "macos");
    runtime.key(KeyEvent {
        key: Key::Command('z'),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..Mods::default()
        },
    });
    settle(runtime);
}

#[test]
fn a_paste_gives_the_fields_mod_z_back() {
    let mut runtime = scene("several");
    right_click(&mut runtime, "t4");
    choose(&mut runtime, "Settle");
    answer_for(&mut runtime, "t4", None);
    runtime.click("message");
    crate::pasted::paste(&mut runtime, "words");
    let before = commands(&runtime).len();
    undo_key(&mut runtime);
    assert_eq!(commands(&runtime).len(), before);
}

#[test]
fn a_part_that_is_refused_is_named() {
    let mut runtime = scene("several");
    pick(&mut runtime, "t3");
    pick(&mut runtime, "t4");
    right_click(&mut runtime, "t4");
    choose(&mut runtime, "Settle (3)");
    answer_for(&mut runtime, "t2", None);
    answer_for(&mut runtime, "t3", Some("It is busy."));
    answer_for(&mut runtime, "t4", None);
    assert_eq!(
        toasts(&runtime),
        [(
            "Failed to settle thread".to_owned(),
            "\"Count the berths\": It is busy.".to_owned()
        )]
    );
}

#[test]
fn several_are_snoozed_to_a_time_and_their_failures_told_together() {
    let mut runtime = scene("several");
    pick(&mut runtime, "t3");
    pick(&mut runtime, "t4");
    right_click(&mut runtime, "t4");
    choose(&mut runtime, "Snooze (3)");
    let first = entries(&runtime);
    let first = first
        .iter()
        .find(|one| one.contains("hour"))
        .expect("a time");
    choose(&mut runtime, first);
    assert_eq!(commands(&runtime).len(), 3);
    assert!(
        commands(&runtime)
            .iter()
            .all(|one| one["type"] == "thread.snooze")
    );
    answer_for(&mut runtime, "t2", Some("Not now."));
    assert!(toasts(&runtime).is_empty(), "told when the last has ended");
    answer_for(&mut runtime, "t3", Some("No."));
    answer_for(&mut runtime, "t4", None);
    assert_eq!(
        toasts(&runtime),
        [(
            "Failed to snooze 2 threads".to_owned(),
            "\"Fog signal starts late\": Not now.\n\"Count the berths\": No.".to_owned()
        )]
    );
}

#[test]
fn the_dialog_of_a_snooze_time_is_for_all_that_are_selected() {
    let mut runtime = scene("several");
    pick(&mut runtime, "t3");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Snooze (2)");
    choose(&mut runtime, "Custom…");
    wait_out_a_double_click(&mut runtime);
    runtime.click("snooze-confirm");
    settle(&mut runtime);
    let commands = commands(&runtime);
    let threads: Vec<&Value> = commands.iter().map(|one| &one["threadId"]).collect();
    assert_eq!(threads, ["t2", "t3"]);
}

#[test]
fn shift_selects_a_range_and_escape_or_a_plain_press_ends_it() {
    let mut runtime = scene("several");
    click_holding(&mut runtime, "t4/card", SHIFT);
    assert_eq!(picked(&runtime), ["t2", "t3", "t4"]);
    // The range is taken from where it began.
    click_holding(&mut runtime, "t5/card", SHIFT);
    assert_eq!(picked(&runtime), ["t2", "t3", "t4", "t5"]);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(picked(&runtime).is_empty());

    pick(&mut runtime, "t4");
    runtime.click("t5/card");
    settle(&mut runtime);
    assert!(picked(&runtime).is_empty());
    assert_eq!(main_of(&runtime).thread_id(), Some("t5"));
}

#[test]
fn the_menu_of_several_is_the_web_apps_and_unpins_what_is_pinned() {
    let mut runtime = scene("several");
    pick(&mut runtime, "t1");
    pick(&mut runtime, "t3");
    right_click(&mut runtime, "t3");
    assert_eq!(
        entries(&runtime),
        [
            "Unpin (1)",
            "Snooze (3)",
            "Settle (3)",
            "Mark unread (3)",
            "Delete (3)"
        ]
    );
    choose(&mut runtime, "Unpin (1)");
    assert_eq!(commands(&runtime), [command("thread.unpin", "t1")]);
    assert!(picked(&runtime).is_empty());

    // On a row that is not selected the menu is that row's own.
    pick(&mut runtime, "t3");
    right_click(&mut runtime, "t5");
    assert!(entries(&runtime).iter().any(|one| one == "Archive"));
}

#[test]
fn unpinning_asks_first_where_that_is_switched_on() {
    let mut runtime = scene("several");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_preference("confirmThreadUnpin", true.into());
    // One, from its menu: no is no.
    right_click(&mut runtime, "t1");
    choose(&mut runtime, "Unpin");
    assert!(runtime.find("unpin-thread").is_some());
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-cancel");
    settle(&mut runtime);
    assert!(commands(&runtime).is_empty());
    right_click(&mut runtime, "t1");
    choose(&mut runtime, "Unpin");
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    assert_eq!(commands(&runtime), [command("thread.unpin", "t1")]);
    answer_for(&mut runtime, "t1", None);

    // Several are asked about once.
    pick(&mut runtime, "t1");
    pick(&mut runtime, "t3");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Unpin (1)");
    assert!(runtime.find("unpin-thread").is_some());
    assert_eq!(commands(&runtime).len(), 1);
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    assert_eq!(
        commands(&runtime),
        ["t1", "t1"].map(|thread| command("thread.unpin", thread))
    );
    assert!(runtime.find("unpin-thread").is_none());
    assert!(picked(&runtime).is_empty());
}

/// The list says how the title asked for last for `thread` ended.
fn title_is(runtime: &mut Runtime<App>, thread: &'static str, status: &'static str) {
    let all = calls(runtime, "orchestration.dispatchCommand");
    let asked = all.iter().rev();
    let request = { asked.filter(|call| call.payload["threadId"] == thread) }
        .find_map(|call| call.payload["commandId"].as_str())
        .expect(thread)
        .to_owned();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for row in shell.threads.iter_mut().filter(|row| row.id == thread) {
            let mut changed = (**row).clone();
            changed.menu.retitled = Some(Retitled {
                request: request.clone(),
                status: status.into(),
                message: None,
            });
            *row = Arc::new(changed);
        }
        let mut view = main.view.clone();
        view.shell = Arc::new(shell);
        main.show_at_once(view);
    });
    runtime.frame(FRAME);
    settle(runtime);
}

#[test]
fn how_the_new_titles_of_several_ended_is_said_once() {
    let mut runtime = scene("several");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["threadTitleRegeneration"] = json!(true);
        main.set_config(&config);
    });
    settle(&mut runtime);
    let ask = |runtime: &mut Runtime<App>| {
        pick(runtime, "t3");
        pick(runtime, "t4");
        right_click(runtime, "t4");
        choose(runtime, "Regenerate titles (3)");
    };

    ask(&mut runtime);
    answer_for(&mut runtime, "t2", Some("Busy."));
    answer_for(&mut runtime, "t3", None);
    answer_for(&mut runtime, "t4", None);
    title_is(&mut runtime, "t3", "unchanged");
    assert!(toasts(&runtime).is_empty(), "told when the last has ended");
    title_is(&mut runtime, "t4", "renamed");
    let failed = (
        "Failed to regenerate 1 of 3 thread titles".to_owned(),
        "\"Fog signal starts late\": Busy.".to_owned(),
    );
    assert_eq!(toasts(&runtime), std::slice::from_ref(&failed));

    ask(&mut runtime);
    for thread in ["t2", "t3", "t4"] {
        answer_for(&mut runtime, thread, None);
    }
    title_is(&mut runtime, "t2", "unchanged");
    title_is(&mut runtime, "t3", "unchanged");
    title_is(&mut runtime, "t4", "renamed");
    let kept = (
        "Kept 2 of 3 titles".to_owned(),
        "Those titles already fit their threads.".to_owned(),
    );
    // The newest is said first.
    assert_eq!(toasts(&runtime), [kept, failed]);
}

#[test]
fn several_are_marked_unread() {
    let mut runtime = scene("several");
    pick(&mut runtime, "t3");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Mark unread (2)");
    assert_eq!(
        commands(&runtime),
        ["t2", "t3"].map(|thread| command("thread.mark-unread", thread))
    );
}

#[test]
fn several_are_deleted_one_after_the_other_after_one_question() {
    let mut runtime = scene("several");
    pick(&mut runtime, "t3");
    pick(&mut runtime, "t4");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Delete (3)");
    assert!(runtime.find("delete-threads").is_some());
    // The second press of a double click does not answer the question it opened.
    runtime.click("delete-confirm");
    settle(&mut runtime);
    assert!(commands(&runtime).is_empty());
    // Escape is a no: nothing is deleted and the selection stays.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("delete-threads").is_none());
    assert!(commands(&runtime).is_empty());
    assert_eq!(picked(&runtime).len(), 3);

    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Delete (3)");
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    assert_eq!(commands(&runtime), [command("thread.delete", "t2")]);
    answer_for(&mut runtime, "t2", None);
    assert_eq!(commands(&runtime).len(), 2);
    answer_for(&mut runtime, "t3", Some("It is busy."));
    answer_for(&mut runtime, "t4", None);
    assert_eq!(
        commands(&runtime),
        ["t2", "t3", "t4"].map(|thread| command("thread.delete", thread))
    );
    assert_eq!(
        toasts(&runtime),
        [(
            "Failed to delete threads".to_owned(),
            "\"Count the berths\": It is busy.".to_owned()
        )]
    );
    // The refused one is still selected, for another try; the deleted ones are not.
    assert_eq!(picked(&runtime), ["t3"]);
}

#[test]
fn a_deletion_whose_answer_was_lost_is_not_called_failed() {
    let mut runtime = scene("several");
    pick(&mut runtime, "t3");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Delete (2)");
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    let number = sent(&runtime).last().expect("a deletion").0;
    let main = runtime.state.main_mut().expect("the main screen");
    let answer = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection was lost.".to_owned(),
    });
    main.heard(Event::Answered { number, answer });
    settle(&mut runtime);
    answer_for(&mut runtime, "t3", None);
    assert_eq!(
        toasts(&runtime),
        [(
            "It is not known whether the thread was deleted".to_owned(),
            "\"Fog signal starts late\": The connection was lost.".to_owned()
        )]
    );
}

#[test]
fn several_are_deleted_without_a_question_where_that_is_switched_off() {
    let mut runtime = scene("several");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_preference("confirmThreadDelete", false.into());
    pick(&mut runtime, "t3");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Delete (2)");
    assert!(runtime.find("delete-threads").is_none());
    assert_eq!(commands(&runtime), [command("thread.delete", "t2")]);

    // Those on their way are not counted again.
    pick(&mut runtime, "t4");
    right_click(&mut runtime, "t4");
    assert!(entries(&runtime).iter().any(|one| one == "Delete (1)"));
}

#[test]
fn a_thread_that_left_the_list_after_the_question_is_said_to_be_kept() {
    let mut runtime = scene("several");
    runtime.click("Settled");
    settle(&mut runtime);
    pick(&mut runtime, "t6");
    right_click(&mut runtime, "t6");
    choose(&mut runtime, "Delete (2)");
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    runtime.click("Settled");
    settle(&mut runtime);
    answer_for(&mut runtime, "t2", None);
    assert_eq!(commands(&runtime), [command("thread.delete", "t2")]);
    assert_eq!(
        toasts(&runtime),
        [(
            "Not deleted".to_owned(),
            "\"Old tide tables\": it is no longer in the list".to_owned()
        )]
    );
}

/// The settled thread is selected, then its shelf closed: it is no part of what is done.
#[test]
fn a_selected_thread_that_is_not_drawn_is_not_counted_or_deleted() {
    let mut runtime = scene("several");
    runtime.click("Settled");
    settle(&mut runtime);
    pick(&mut runtime, "t6");
    pick(&mut runtime, "t4");
    assert_eq!(picked(&runtime), ["t2", "t4", "t6"]);
    runtime.click("Settled");
    settle(&mut runtime);
    right_click(&mut runtime, "t4");
    assert!(entries(&runtime).iter().any(|one| one == "Snooze (2)"));
    choose(&mut runtime, "Delete (2)");
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    answer_for(&mut runtime, "t2", None);
    answer_for(&mut runtime, "t4", None);
    assert_eq!(
        commands(&runtime),
        ["t2", "t4"].map(|thread| command("thread.delete", thread))
    );
}

#[test]
fn the_menu_of_a_selected_threads_tab_is_for_that_thread_alone() {
    let mut runtime = scene("several");
    pick(&mut runtime, "t3");
    let elements = runtime.elements();
    let tab = elements.iter().find(|one| one.role == "tab");
    let [x, y, w, h] = tab.expect("the open thread's tab").rect;
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    choose(&mut runtime, "Mark unread");
    assert_eq!(commands(&runtime), [command("thread.mark-unread", "t2")]);
}

#[test]
fn a_dragged_row_leaves_the_selection_as_it_was() {
    // A selected row, then one that is not.
    for (thread, onto) in [("t3", "t2"), ("t5", "t4")] {
        let mut runtime = scene("several");
        pick(&mut runtime, "t3");
        let (x, y) = row_at(&runtime, thread).expect("drawn");
        let (_, to) = row_at(&runtime, onto).expect("drawn");
        runtime.pointer_down(x, y);
        runtime.frame(FRAME);
        runtime.pointer_move(x, to - 16.0);
        settle(&mut runtime);
        runtime.pointer_up(x, to - 16.0);
        settle(&mut runtime);
        assert!(!commands(&runtime).is_empty(), "{thread} was not dragged");
        assert_eq!(picked(&runtime), ["t2", "t3"]);
        assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
    }
}

#[test]
fn several_of_two_servers_are_deleted_each_on_its_own() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    let there =
        |runtime: &Runtime<App>, thread: &str| runtime.find(&format!("{thread}/card")).is_some();
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && there(runtime, "one")
    });
    // The open one is what the selection starts from: one of each server.
    pick(&mut runtime, "one");
    right_click(&mut runtime, "one");
    choose(&mut runtime, "Settle (2)");
    // The menu is on the screen of the other server, and goes all the same.
    assert!(entries(&runtime).is_empty(), "{:?}", entries(&runtime));
    until(
        &mut runtime,
        "both are settled and offered back",
        |runtime| {
            let shown = runtime.state.main().and_then(|main| main.undo_offer());
            let beside = runtime.state.machines.parked(&id_a);
            !there(runtime, "one")
                && !there(runtime, "two")
                && shown.is_some()
                && beside.and_then(|main| main.undo_offer()).is_some()
        },
    );
    // One press, both servers.
    undo_key(&mut runtime);
    until(&mut runtime, "both are back", |runtime| {
        there(runtime, "one") && there(runtime, "two")
    });
    settle(&mut runtime);
    assert!(runtime.find("undo-last").is_none());
    pick(&mut runtime, "one");
    pick(&mut runtime, "two");
    right_click(&mut runtime, "one");
    choose(&mut runtime, "Snooze (2)");
    choose(&mut runtime, "Custom…");
    assert!(entries(&runtime).is_empty(), "{:?}", entries(&runtime));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    right_click(&mut runtime, "one");
    choose(&mut runtime, "Delete (2)");
    assert!(entries(&runtime).is_empty(), "{:?}", entries(&runtime));
    let asked = |runtime: &Runtime<App>| {
        runtime.elements().into_iter().any(|one| {
            let said = [one.text, one.label, one.accessible_name];
            let mut said = said.into_iter().flatten();
            said.any(|said| said.contains("1 on ") && said.contains(", 1 on "))
        })
    };
    assert!(
        asked(&runtime),
        "the question says how many of which server"
    );
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    until(&mut runtime, "both are deleted", |runtime| {
        !there(runtime, "one") && !there(runtime, "two")
    });
    settle(&mut runtime);
    let main = runtime.state.main().expect("the screen");
    assert!(main.picked().is_empty());
    assert!(toasts(&runtime).is_empty(), "{:?}", toasts(&runtime));
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&id_b));

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// Where the row of a thread is drawn.
fn row_at(runtime: &Runtime<App>, thread: &str) -> Option<(f32, f32)> {
    let card = format!("{thread}/card");
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(&card));
    let [x, y, w, h] = found.expect("the thread's row").rect;
    Some((x + w / 2.0, y + h / 2.0))
}

#[test]
fn a_file_dropped_on_a_row_goes_to_that_threads_message() {
    let mut runtime = scene("several");
    let folder = tempfile::tempdir().expect("a folder");
    let note = folder.path().join("note.txt");
    std::fs::write(&note, "x").expect("written");
    let row = row_at(&runtime, "t3");
    runtime.drag_files(vec![note.clone()], row);
    settle(&mut runtime);
    assert!(
        runtime.find("folder-drop").is_none(),
        "the row takes them itself"
    );
    runtime.drop_files(vec![note], row);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t3"));
    let files: Vec<&str> = { main_of(&runtime).files().iter() }
        .map(|file| file.name.as_str())
        .collect();
    assert_eq!(files, ["note.txt"]);
    assert!(toasts(&runtime).is_empty());
}

#[test]
fn a_machine_is_filtered_out_of_the_list_and_stays_out_over_a_restart() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, id_b) = pair_both(&store, &link_a, &link_b);
    let there =
        |runtime: &Runtime<App>, thread: &str| runtime.find(&format!("{thread}/card")).is_some();
    let started_with = |both: bool| {
        let mut runtime = started(&store);
        until(&mut runtime, "the threads", |runtime| {
            there(runtime, "two") && (!both || there(runtime, "one"))
        });
        runtime
    };
    let press = |runtime: &mut Runtime<App>, key: &str| {
        runtime.click(key);
        settle(runtime);
    };

    let mut runtime = started_with(true);
    press(&mut runtime, "project-list");
    assert!(runtime.find("machines-all").is_none(), "folded");
    press(&mut runtime, "machines-filter");
    // A pinned machine is listed first.
    for (first, second) in [(&id_a, &id_b), (&id_b, &id_a)] {
        runtime.state.pin_machine(first, true);
        runtime.state.pin_machine(second, false);
        settle(&mut runtime);
        let top = |id: &str| place(&runtime, &format!("machine:{id}"))[1];
        assert!(top(first) < top(second));
    }
    press(&mut runtime, &format!("machine:{id_a}"));
    assert!(!there(&runtime, "one") && there(&runtime, "two"));
    drop(runtime);

    let mut runtime = started_with(false);
    assert!(!there(&runtime, "one"));
    press(&mut runtime, "project-list");
    // Unfolded, as something is filtered out. All of them, then none.
    press(&mut runtime, "machines-all");
    assert!(there(&runtime, "one") && there(&runtime, "two"));
    press(&mut runtime, "machines-all");
    assert!(!there(&runtime, "one") && !there(&runtime, "two"));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    press(&mut runtime, "show-all-environments");
    assert!(there(&runtime, "one") && there(&runtime, "two"));

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// Where the element of this key is drawn.
fn place(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let all = runtime.elements();
    let found = all.iter().find(|one| one.key.as_deref() == Some(key));
    found.expect(key).rect
}

/// The list's width as it is drawn.
fn list_width(runtime: &Runtime<App>) -> u32 {
    let [_, _, wide, _] = place(runtime, "sidebar");
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a width"
    )]
    let wide = wide.round() as u32;
    wide
}

fn edge(runtime: &Runtime<App>) -> (f32, f32) {
    let [x, y, w, h] = place(runtime, "list-resize");
    (x + w / 2.0, y + h / 2.0)
}

fn drag_edge(runtime: &mut Runtime<App>, by: f32) {
    let (x, y) = edge(runtime);
    runtime.pointer_down(x, y);
    runtime.pointer_move(x + by / 2.0, y);
    runtime.pointer_move(x + by, y);
    runtime.pointer_up(x + by, y);
    settle(runtime);
}

pub(crate) fn kept_in(runtime: &mut Runtime<App>, folder: &std::path::Path) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_tidy(Store::new(folder), Default::default());
    settle(runtime);
}

#[test]
fn the_width_of_the_list_is_dragged_and_is_there_after_a_restart() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene("several");
    kept_in(&mut runtime, folder.path());
    assert_eq!(list_width(&runtime), 256);
    drag_edge(&mut runtime, 80.0);
    assert_eq!(list_width(&runtime), 336);

    let mut again = scene("several");
    kept_in(&mut again, folder.path());
    assert_eq!(list_width(&again), 336);

    // Twice pressed, the edge gives the first width back, and that is kept too.
    let (x, y) = edge(&again);
    for _ in 0..2 {
        again.pointer_down(x, y);
        again.pointer_up(x, y);
    }
    settle(&mut again);
    assert_eq!(list_width(&again), 256);
    assert_eq!(Store::new(folder.path()).list_width(), None);
}

#[test]
fn the_list_has_its_least_and_hides_when_dragged_far_in() {
    let mut runtime = scene("several");
    drag_edge(&mut runtime, -100.0);
    assert_eq!(list_width(&runtime), 208);
    drag_edge(&mut runtime, -200.0);
    assert!(main_of(&runtime).sidebar_hidden);
}

fn said(runtime: &Runtime<App>, name: &str) -> bool {
    let all = runtime.elements();
    all.iter()
        .any(|one| one.accessible_name.as_deref() == Some(name))
}

#[test]
fn settled_threads_come_a_page_at_a_time() {
    let mut runtime = scene("several-old");
    runtime.click("Settled");
    settle(&mut runtime);
    assert!(said(&runtime, "Settled, 35"));
    // The list goes to the end of what was opened.
    assert!(said(&runtime, "Show 25 more"));
    runtime.click("settled-more");
    settle(&mut runtime);
    assert!(runtime.find("settled-more").is_none());
}

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<Call> {
    let mut all = Vec::new();
    for action in actions(runtime) {
        if let Action::Call { call, .. } = action
            && call.method == method
        {
            all.push(call.clone());
        }
    }
    all
}

#[test]
fn a_project_is_pinned_from_the_filter() {
    let mut runtime = scene("several");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&json!({"environment": {"capabilities": {"projectOrganization": true}}}));
    settle(&mut runtime);
    runtime.click("project-list");
    settle(&mut runtime);
    assert!(said(&runtime, "Pin Lighthouse"));
    runtime.click("pin:p1");
    settle(&mut runtime);
    let calls = calls(&runtime, "projects.mutate");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].payload["type"], "project.update");
    assert_eq!(calls[0].payload["projectId"], "p1");
    assert_eq!(calls[0].payload["pinned"], true);
}

/// What files do is heard in the next frame; a change before it would only draw first.
fn files_settle(runtime: &mut Runtime<App>) {
    runtime.frame(crate::FRAME);
    settle(runtime);
}

/// The scene's server, made to have its data in `folder`, so that its paths are this machine's.
pub fn keeps_data_in(runtime: &mut Runtime<App>, folder: &Path) {
    std::fs::write(folder.join("environment-id"), "here").expect("written");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&json!({
        "environment": {"environmentId": "here"},
        "keybindingsConfigPath": folder.join("keybindings.json"),
    }));
    settle(runtime);
}

#[test]
fn folders_dropped_on_the_list_become_projects_one_after_the_other() {
    let mut runtime = scene("several");
    let data = tempfile::tempdir().expect("a folder");
    keeps_data_in(&mut runtime, data.path());
    let [first, second] = ["Pharos", "Quay"].map(|name| data.path().join(name));
    std::fs::create_dir(&first).expect("made");
    std::fs::create_dir(&second).expect("made");
    let note = data.path().join("note.txt");
    std::fs::write(&note, "x").expect("written");
    // Over the list's head: a row takes what is dropped on it.
    let over = Some((100.0, 26.0));
    runtime.drag_files(vec![first.clone()], over);
    files_settle(&mut runtime);
    assert!(runtime.find("folder-drop").is_some());
    runtime.drag_files_leave();
    files_settle(&mut runtime);
    assert!(runtime.find("folder-drop").is_none());

    runtime.drop_files(vec![first.clone(), note, second.clone()], over);
    files_settle(&mut runtime);
    assert!(runtime.find("folder-drop").is_none());
    let refused = (
        "Only folders can be added as projects".to_owned(),
        "Drop files on a thread to attach them.".to_owned(),
    );
    assert!(toasts(&runtime).contains(&refused));
    let added = calls(&runtime, "projects.mutate");
    assert_eq!(added.len(), 1, "one at a time");
    assert_eq!(added[0].payload["type"], "project.create");
    assert_eq!(added[0].payload["workspaceRoot"], json!(first));
    assert_eq!(added[0].payload["createWorkspaceRootIfMissing"], false);
}

/// What a test can say of the ends of a drag: Rune hears of the drop and of the leaving, and a drag
/// given up with Escape or taken to another app is a leaving too. That the system says so in each
/// case is its own word; where it says nothing, the pointer's next move or press ends it.
#[test]
fn the_cover_for_folders_goes_with_every_end_of_a_drag() {
    let mut runtime = scene("several");
    let folder = tempfile::tempdir().expect("a folder");
    let over = Some((100.0, 26.0));
    let row = row_at(&runtime, "t3");
    let covered = |runtime: &Runtime<App>| runtime.find("folder-drop").is_some();
    let hold = |runtime: &mut Runtime<App>, at| {
        runtime.drag_files(vec![folder.path().to_owned()], at);
        files_settle(runtime);
    };

    hold(&mut runtime, over);
    assert!(covered(&runtime));
    // It is there as long as the files are moved about, but for a row, which takes them itself.
    runtime.drag_files_to(Some((120.0, 30.0)));
    files_settle(&mut runtime);
    assert!(covered(&runtime));
    runtime.drag_files_to(row);
    files_settle(&mut runtime);
    assert!(!covered(&runtime));
    assert_eq!(main_of(&runtime).files_over_row(), Some("t3"));
    runtime.drag_files_to(over);
    files_settle(&mut runtime);
    assert!(covered(&runtime));
    assert_eq!(main_of(&runtime).files_over_row(), None);
    runtime.drag_files_leave();
    files_settle(&mut runtime);
    assert!(!covered(&runtime), "leaving, and given up with Escape");

    // Another app comes to the front: the files are still over the list until they leave it.
    hold(&mut runtime, over);
    runtime.window_focus(false);
    files_settle(&mut runtime);
    assert!(covered(&runtime));
    runtime.drag_files_leave();
    files_settle(&mut runtime);
    assert!(!covered(&runtime), "another app");
    runtime.window_focus(true);
    files_settle(&mut runtime);
    assert!(!covered(&runtime));

    // Nobody says that the drag is over, as while a dropped file is still being written.
    hold(&mut runtime, over);
    assert!(covered(&runtime));
    runtime.pointer_move(700.0, 300.0);
    files_settle(&mut runtime);
    assert!(!covered(&runtime), "a move");
    runtime.drag_files_leave();
    files_settle(&mut runtime);

    hold(&mut runtime, over);
    assert!(covered(&runtime));
    runtime.pointer_down(700.0, 300.0);
    files_settle(&mut runtime);
    assert!(!covered(&runtime), "a press");
    runtime.pointer_up(700.0, 300.0);
    runtime.drag_files_leave();
    files_settle(&mut runtime);

    hold(&mut runtime, row);
    assert_eq!(main_of(&runtime).files_over_row(), Some("t3"));
    runtime.pointer_move(700.0, 310.0);
    files_settle(&mut runtime);
    assert_eq!(main_of(&runtime).files_over_row(), None);
}

/// Files come over the list of one server and leave while another one's thread is open.
#[test]
fn the_cover_for_folders_does_not_stay_on_the_server_it_began_on() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (_, id_b) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    runtime.drag_files(vec![own.path().to_owned()], Some((100.0, 26.0)));
    files_settle(&mut runtime);
    assert!(runtime.find("folder-drop").is_some());
    crate::keyboard::step(&mut runtime, false);
    until(&mut runtime, "the other server's thread", |runtime| {
        open(runtime) == Some("one")
    });
    let began = |runtime: &Runtime<App>| {
        let main = runtime.state.machines.parked(&id_b);
        main.expect("the first server").files_over_list()
    };
    assert!(began(&runtime));
    runtime.drag_files_leave();
    files_settle(&mut runtime);
    assert!(!began(&runtime));
    crate::keyboard::step(&mut runtime, true);
    until(&mut runtime, "back again", |runtime| {
        open(runtime) == Some("two")
    });
    assert!(runtime.find("folder-drop").is_none());

    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// More than a start of the app may be given at once: each is taken, and one that fails is named.
#[test]
fn many_folders_dropped_together_are_all_taken() {
    let mut runtime = scene("several");
    let data = tempfile::tempdir().expect("a folder");
    keeps_data_in(&mut runtime, data.path());
    let folders: Vec<_> = (0..12)
        .map(|number| {
            let folder = data.path().join(format!("quay-{number}"));
            std::fs::create_dir(&folder).expect("made");
            folder
        })
        .collect();
    runtime.drop_files(folders, Some((100.0, 26.0)));
    files_settle(&mut runtime);
    assert!(toasts(&runtime).is_empty());
    assert_eq!(runtime.state.outside_waiting(), 11);
    let mut sent = actions(&runtime).iter().rev();
    let number = sent.find_map(|action| match action {
        Action::Call { number, call } if call.method == "projects.mutate" => Some(*number),
        _ => None,
    });
    let main = runtime.state.main_mut().expect("the main screen");
    let answer = Err(Refusal {
        tag: String::new(),
        text: "It is busy.".to_owned(),
    });
    let number = number.expect("the first folder");
    main.heard(Event::Answered { number, answer });
    settle(&mut runtime);
    let failed = (
        "Could not add \"quay-0\"".to_owned(),
        "It is busy.".to_owned(),
    );
    assert!(toasts(&runtime).contains(&failed));
}

/// Twenty threads more than fit the sidebar, none pinned, and those of `new`, which are newer.
pub(crate) fn full_list(runtime: &mut Runtime<App>, new: &[&str]) {
    let thread = |id: &str, title: &str, minute: usize| {
        let at = format!("2026-12-21T{:02}:{:02}:00Z", 9 + minute / 60, minute % 60);
        json!({
            "id": id, "projectId": "p1", "title": title,
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "status": "completed", "latestRunId": "r",
            "latestRunStartedAt": at, "latestRunCompletedAt": at, "lastVisitedAt": at,
            "createdAt": at, "updatedAt": at,
        })
    };
    let mut threads: Vec<Value> = (1..=30)
        .map(|at| thread(&format!("t{at}"), &format!("Tide table {at}"), at))
        .collect();
    threads.extend((new.iter().enumerate()).map(|(at, title)| thread(title, title, 40 + at)));
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p1", "title": "Lighthouse", "workspaceRoot": "/work/lighthouse"}],
        "threads": threads,
    }});
    let item = serde_json::from_value::<ShellItem>(item).expect("a snapshot");
    let mut fold = ShellFold::default();
    fold.apply(item);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.shell = Arc::new(fold.view());
        main.show_at_once(view);
    });
    settle(runtime);
}

pub(crate) fn list_rect(runtime: &Runtime<App>) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let list = all.find(|one| one.key.as_deref() == Some("thread-list"));
    list.expect("the list").rect
}

/// The top edge of the card with this title, and that of the list.
fn card_and_list(runtime: &Runtime<App>, title: &str) -> Option<(f32, f32)> {
    let list = list_rect(runtime)[1];
    let mut all = runtime.elements().into_iter();
    let card = all.find(|one| {
        let name = one.accessible_name.as_deref().unwrap_or_default();
        !one.exiting && one.role == "listitem" && name.starts_with(&format!("{title},"))
    })?;
    Some((card.rect[1], list))
}

/// As `overflow-anchor` in a browser: a list that stands at its top shows what arrives above its
/// first card, and one that is read further down stays where it is.
#[test]
fn a_new_thread_is_seen_at_the_top_of_a_full_list() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    let (first, list) = card_and_list(&runtime, "Tide table 30").expect("the newest card");
    assert!(first >= list, "{first} {list}");

    full_list(&mut runtime, &["Fresh lamp"]);
    let (card, list) = card_and_list(&runtime, "Fresh lamp").expect("the new card");
    assert!(
        card >= list,
        "the new card is above the list: {card} {list}"
    );

    let at = list_rect(&runtime);
    runtime.wheel(at[0] + at[2] / 2.0, at[1] + at[3] / 2.0, -200.0);
    settle(&mut runtime);
    let (read, _) = card_and_list(&runtime, "Tide table 25").expect("a card further down");
    full_list(&mut runtime, &["Fresh lamp", "Second lamp"]);
    let (after, _) = card_and_list(&runtime, "Tide table 25").expect("the card that was read");
    assert_eq!(read, after);
}

#[test]
fn a_row_that_a_server_just_moved_takes_no_press() {
    let mut runtime = crate::scene("tools");
    let open = |runtime: &rune::Runtime<talia_native::app::App>| {
        let main = runtime.state.main().expect("paired");
        main.thread_id().map(str::to_owned)
    };
    runtime.update(|app, _| {
        app.shift_guard = true;
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let shell = std::sync::Arc::make_mut(&mut view.shell);
        // The row above the one aimed at goes.
        shell.threads.retain(|row| row.id != "t3");
        main.show_at_once(view);
    });
    crate::settle(&mut runtime);
    let before = open(&runtime);
    let [x, y, width, height] = crate::threads::row_of(&runtime, "t4");
    let [x, y] = [x + width / 2.0, y + height / 2.0];
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    crate::settle(&mut runtime);
    // The scene's clock stands still, so the half second is not over.
    assert_eq!(open(&runtime), before);
}

/// The list's card with this title, and where it is.
pub(crate) fn card_rect(runtime: &Runtime<App>, title: &str) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let card = all.find(|one| {
        let name = one.accessible_name.as_deref().unwrap_or_default();
        !one.exiting && one.role == "listitem" && name.starts_with(&format!("{title},"))
    });
    card.expect("the card is drawn").rect
}

pub(crate) fn in_sight(runtime: &Runtime<App>, title: &str) {
    let ([_, top, _, height], [_, list, _, room]) = (card_rect(runtime, title), list_rect(runtime));
    assert!(
        top >= list - 0.5 && top + height <= list + room + 0.5,
        "{title} at {top}+{height} in a list at {list}+{room}"
    );
}

/// As `sidebar/routeReveal.ts`: the list follows to a thread that is opened out of its sight,
/// and stays where it is when the pointer is on the row that opened it.
#[test]
fn the_list_scrolls_to_a_thread_that_is_opened_by_a_key() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    crate::keyboard::letter(&mut runtime, '1');
    in_sight(&runtime, "Tide table 30");
    // The one before the first is the last.
    crate::keyboard::step(&mut runtime, true);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    in_sight(&runtime, "Tide table 1");
    crate::keyboard::step(&mut runtime, false);
    assert_eq!(main_of(&runtime).thread_id(), Some("t30"));
    in_sight(&runtime, "Tide table 30");

    // A row that is half out of sight and is pressed stays under the pointer.
    let [x, top, width, height] = card_rect(&runtime, "Tide table 29");
    let [left, list, wide, room] = list_rect(&runtime);
    let half_of_it = list - top - height / 2.0;
    runtime.wheel(left + wide / 2.0, list + room / 2.0, half_of_it);
    settle(&mut runtime);
    let [_, half, ..] = card_rect(&runtime, "Tide table 29");
    assert!(half < list, "{half} {list}");
    let (x, y) = (x + width / 2.0, list + height / 4.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t29"));
    let [_, after, ..] = card_rect(&runtime, "Tide table 29");
    assert!(
        (after - half).abs() < 0.5,
        "it moved from {half} to {after}"
    );
}

/// As `useLocalStorage` in `Sidebar.tsx`: opened or closed by hand, a section is so again.
#[test]
fn a_section_opened_or_closed_by_hand_is_so_again_after_a_restart() {
    let folder = tempfile::tempdir().expect("a folder");
    let started = || {
        let mut runtime = scene("several");
        kept_in(&mut runtime, folder.path());
        // One thread sleeps, so that both shelves are there.
        let until = runtime.state.time() + 3 * 60 * 60_000;
        let main = runtime.state.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        let row = shell.threads.iter_mut().find(|row| row.id == "t4");
        let row = row.expect("the thread");
        *row = Arc::new((**row).clone().snoozed(until));
        main.view.shell = Arc::new(shell);
        settle(&mut runtime);
        runtime
    };
    let open = |runtime: &Runtime<App>| {
        ["Snoozed", "Settled"].map(|name| {
            let all = runtime.elements();
            let found = all.iter().find(|one| one.key.as_deref() == Some(name));
            found.expect(name).expanded
        })
    };
    let press = |runtime: &mut Runtime<App>, name: &str| {
        runtime.click(name);
        settle(runtime);
    };

    let mut runtime = started();
    assert_eq!(open(&runtime), [Some(false), Some(false)]);
    press(&mut runtime, "Settled");
    press(&mut runtime, "Snoozed");
    press(&mut runtime, "Snoozed");
    assert_eq!(open(&runtime), [Some(false), Some(true)]);
    assert_eq!(open(&started()), [Some(false), Some(true)]);

    let mut again = started();
    press(&mut again, "Settled");
    press(&mut again, "Snoozed");
    assert_eq!(open(&started()), [Some(true), Some(false)]);
}
