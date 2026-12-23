//! Tidying the thread list: selecting several, ordering by hand, undo, its width, the filter by machine.

use rune::{Key, KeyEvent, Mods, PhysicalInput, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::{Action, Event, Refusal};

use crate::threads::{choose, right_click, wait_out_a_double_click};
use crate::window::{actions, main_of};
use crate::{scene, settle};

const CTRL: Mods = Mods {
    cmd: true,
    shift: false,
    ctrl: false,
    alt: false,
    logo: false,
};
const SHIFT: Mods = Mods {
    cmd: false,
    shift: true,
    ctrl: false,
    alt: false,
    logo: false,
};

fn click_holding(runtime: &mut Runtime<App>, key: &str, mods: Mods) {
    runtime.physical_input(PhysicalInput::Modifiers(mods));
    runtime.click(key);
    runtime.physical_input(PhysicalInput::Modifiers(Mods::default()));
    settle(runtime);
}

fn pick(runtime: &mut Runtime<App>, thread: &str) {
    click_holding(runtime, &format!("{thread}/card"), CTRL);
}

fn picked(runtime: &Runtime<App>) -> Vec<String> {
    let mut all = main_of(runtime).picked().to_vec();
    all.sort();
    all
}

/// The commands sent so far, with the numbers their answers go by.
fn sent(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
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

fn commands(runtime: &Runtime<App>) -> Vec<Value> {
    sent(runtime).into_iter().map(|(_, value)| value).collect()
}

fn command(kind: &str, thread: &str) -> Value {
    json!({"type": kind, "threadId": thread})
}

/// Answers the command for `thread`: well, or with these words.
fn answer_for(runtime: &mut Runtime<App>, thread: &str, refused: Option<&str>) {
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

fn entries(runtime: &Runtime<App>) -> Vec<String> {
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

fn toasts(runtime: &Runtime<App>) -> Vec<(String, String)> {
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
    assert_eq!(toasts(&runtime)[0].0, "Failed to snooze 1 thread");
    answer_for(&mut runtime, "t3", Some("No."));
    answer_for(&mut runtime, "t4", None);
    assert_eq!(
        toasts(&runtime),
        [(
            "Failed to snooze 2 threads".to_owned(),
            "\"Fog signal starts late\", \"Count the berths\": Not now.".to_owned()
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
}
