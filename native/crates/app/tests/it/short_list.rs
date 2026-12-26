//! The short thread list: choosing it, and what is done to several threads and to rows that moved.

use std::cell::Cell;
use std::sync::Arc;

use rune::{PhysicalKeyCode, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Server};
use talia_native::{SIZE, scenes};
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::{Action, Event, Store};

use crate::held_keys::stroke;
use crate::short_drag::{names, rect, short_in};
use crate::threads::{choose, right_click, wait_out_a_double_click};
use crate::tidy::{
    SHIFT, answer_for, click_holding, command, commands, entries, pick, picked, toasts,
};
use crate::window::main_of;
use crate::{scene, settle};

/// The whole list has room.
const TALL: (f32, f32) = (1400.0, 1700.0);
const ELSEWHERE: &str = "env-build";

thread_local! {
    static LATER: Cell<i64> = const { Cell::new(0) };
}

fn listed(name: &str) -> (Runtime<App>, tempfile::TempDir) {
    LATER.set(0);
    short_in(name, TALL, || scenes::NOW + LATER.get())
}

/// The rows of threads, without headings and drafts.
fn threads(runtime: &Runtime<App>) -> Vec<String> {
    let mut all = names(runtime);
    all.retain(|one| {
        let digits = one.strip_prefix('t').unwrap_or_default();
        !digits.is_empty() && digits.chars().all(|digit| digit.is_ascii_digit())
    });
    all
}

/// The section of a row: the last heading above it.
fn section_of(runtime: &Runtime<App>, thread: &str) -> String {
    let all = names(runtime);
    let at = all.iter().position(|one| one == thread);
    let at = at.unwrap_or_else(|| panic!("no {thread}: {all:?}"));
    let above = all[..at].iter().rev();
    let mut headings = above.filter(|one| one.starts_with("section-") || one.starts_with("group-"));
    headings.next().expect("a heading").clone()
}

fn open_first(runtime: &mut Runtime<App>, thread: &str) {
    runtime.click(&format!("{thread}/card"));
    settle(runtime);
    assert_eq!(main_of(runtime).thread_id(), Some(thread));
}

fn sorted(mut all: Vec<String>) -> Vec<String> {
    all.sort();
    all
}

fn change(runtime: &mut Runtime<App>, change: impl FnOnce(&mut Vec<Arc<ThreadRow>>) + 'static) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        change(&mut Arc::make_mut(&mut view.shell).threads);
        main.show_at_once(view);
    });
    settle(runtime);
}

#[test]
fn a_press_with_ctrl_or_shift_selects_over_sections() {
    let (mut runtime, _folder) = listed("short-list");
    open_first(&mut runtime, "t6");
    pick(&mut runtime, "t10");
    pick(&mut runtime, "t20");
    assert_eq!(picked(&runtime), ["t10", "t20", "t6"]);
    let sections = ["t6", "t10", "t20"].map(|thread| section_of(&runtime, thread));
    assert_ne!(sections[0], sections[1]);
    assert_ne!(sections[1], sections[2]);

    // A plain press ends it, and Shift takes all from the open one on, across the headings.
    open_first(&mut runtime, "t20");
    assert!(picked(&runtime).is_empty());
    click_holding(&mut runtime, "t6/card", SHIFT);
    let all = threads(&runtime);
    let place = |thread: &str| all.iter().position(|one| one == thread).expect("a row");
    let (from, to) = (place("t20"), place("t6"));
    let range = all[from.min(to)..=from.max(to)].to_vec();
    assert!(range.len() > 2, "{all:?}");
    assert_eq!(picked(&runtime), sorted(range));
}

#[test]
fn several_are_settled_from_different_sections() {
    let (mut runtime, _folder) = listed("short-list");
    open_first(&mut runtime, "t6");
    pick(&mut runtime, "t7");
    pick(&mut runtime, "t20");
    right_click(&mut runtime, "t7");
    choose(&mut runtime, "Settle (3)");
    assert_eq!(
        commands(&runtime),
        ["t6", "t7", "t20"].map(|thread| command("thread.settle", thread))
    );
    assert!(picked(&runtime).is_empty());
}

#[test]
fn several_are_snoozed_from_their_menu() {
    let (mut runtime, _folder) = listed("short-list");
    open_first(&mut runtime, "t6");
    pick(&mut runtime, "t7");
    right_click(&mut runtime, "t7");
    choose(&mut runtime, "Snooze (2)");
    let times = entries(&runtime);
    let hour = times.iter().find(|one| one.contains("hour"));
    choose(&mut runtime, hour.expect("a time"));
    let sent = commands(&runtime);
    assert_eq!(sent.len(), 2, "{sent:?}");
    for (one, thread) in sent.iter().zip(["t6", "t7"]) {
        assert_eq!(one["type"], "thread.snooze");
        assert_eq!(one["threadId"], thread);
    }
}

/// The commands the other server was sent, with their numbers.
fn sent_there(runtime: &mut Runtime<App>) -> Vec<(u64, Value)> {
    let there = runtime.state.scripted_aside(ELSEWHERE).expect("the other");
    let Server::Scripted(actions) = &there.server else {
        panic!("a scene has no server");
    };
    let calls = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.payload["type"] == "thread.delete" => {
            Some((*number, call.payload["threadId"].clone()))
        }
        _ => None,
    });
    calls.collect()
}

/// The screens of both servers have one selection and know their server, as the app makes them. A
/// scene's have neither.
fn one_selection(runtime: &mut Runtime<App>, folder: &std::path::Path) {
    let window = talia_native::app::tidy::Shared::default();
    let there = runtime.state.scripted_aside(ELSEWHERE).expect("the other");
    there.quotes.environment = ELSEWHERE.to_owned();
    there.load_tidy(Store::new(folder), Arc::clone(&window));
    let main = runtime.state.main_mut().expect("the main screen");
    main.load_tidy(Store::new(folder), window);
    settle(runtime);
}

#[test]
fn several_of_two_servers_are_deleted_also_one_that_runs() {
    let (mut runtime, folder) = listed("short-list-servers");
    one_selection(&mut runtime, folder.path());
    let own = names(&runtime);
    let own = own
        .iter()
        .find(|one| one.ends_with(":t10") && !one.starts_with(ELSEWHERE));
    let own = own.expect("the first server's row").clone();
    assert_eq!(section_of(&runtime, &own), "section-Working");
    open_first(&mut runtime, "t6");
    pick(&mut runtime, &own);
    pick(&mut runtime, &format!("{ELSEWHERE}:t10"));
    right_click(&mut runtime, "t6");
    choose(&mut runtime, "Delete (3)");
    let asked = runtime.elements().into_iter().any(|one| {
        let said = [one.text, one.label, one.accessible_name];
        let mut said = said.into_iter().flatten();
        said.any(|said| said.contains("2 on ") && said.contains("1 on Build box"))
    });
    assert!(asked, "the question says how many of which server");
    assert!(commands(&runtime).is_empty() && sent_there(&mut runtime).is_empty());
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    let there = sent_there(&mut runtime);
    assert_eq!(there.len(), 1);
    assert_eq!(there[0].1, "t10");
    let answer = Ok(json!({}));
    let number = there[0].0;
    runtime
        .state
        .parked_hears(ELSEWHERE, Event::Answered { number, answer });
    settle(&mut runtime);
    answer_for(&mut runtime, "t6", None);
    answer_for(&mut runtime, "t10", None);
    assert_eq!(
        commands(&runtime),
        ["t6", "t10"].map(|thread| command("thread.delete", thread))
    );
    assert_eq!(sent_there(&mut runtime).len(), 1);
    assert!(toasts(&runtime).is_empty(), "{:?}", toasts(&runtime));
    assert!(picked(&runtime).is_empty());
}

/// What the cards' shelves are has no say: a row of a section that they have not is deleted, and
/// one that has gone into a closed section since the question is kept and named.
#[test]
fn a_thread_that_went_into_a_closed_section_after_the_question_is_kept() {
    let (mut runtime, _folder) = listed("short-list");
    runtime.click("section-Settled");
    settle(&mut runtime);
    assert!(!threads(&runtime).contains(&"t22".to_owned()));
    open_first(&mut runtime, "t6");
    pick(&mut runtime, "t10");
    pick(&mut runtime, "t7");
    right_click(&mut runtime, "t6");
    choose(&mut runtime, "Delete (3)");
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    assert_eq!(commands(&runtime), [command("thread.delete", "t6")]);
    change(&mut runtime, |threads| {
        for row in threads.iter_mut().filter(|row| row.id == "t7") {
            let row = Arc::make_mut(row);
            (row.settled, row.section) = (true, Section::Settled);
        }
    });
    answer_for(&mut runtime, "t6", None);
    answer_for(&mut runtime, "t10", None);
    assert_eq!(
        commands(&runtime),
        ["t6", "t10"].map(|thread| command("thread.delete", thread))
    );
    assert_eq!(
        toasts(&runtime),
        [(
            "Not deleted".to_owned(),
            "\"Name the channel markers\": it is no longer in the list".to_owned()
        )]
    );
}

#[test]
fn a_selected_row_under_a_closed_heading_is_not_counted() {
    let (mut runtime, _folder) = listed("short-list");
    open_first(&mut runtime, "t6");
    for thread in ["t7", "t22", "t10"] {
        pick(&mut runtime, thread);
    }
    assert_eq!(picked(&runtime).len(), 4);
    runtime.click("section-Settled");
    settle(&mut runtime);
    right_click(&mut runtime, "t10");
    let has = |runtime: &Runtime<App>, words: &str| entries(runtime).iter().any(|one| one == words);
    assert!(has(&runtime, "Delete (3)"), "{:?}", entries(&runtime));
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    runtime.click("group-active-g-lamps");
    settle(&mut runtime);
    assert!(!threads(&runtime).contains(&"t7".to_owned()));
    right_click(&mut runtime, "t10");
    choose(&mut runtime, "Delete (2)");
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    answer_for(&mut runtime, "t6", None);
    answer_for(&mut runtime, "t10", None);
    assert_eq!(
        commands(&runtime),
        ["t6", "t10"].map(|thread| command("thread.delete", thread))
    );
}

fn choose_list(runtime: &mut Runtime<App>, list: &'static str) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference("sidebarThreadList", list.into());
    });
    settle(runtime);
}

#[test]
fn a_selection_ends_with_the_list_it_was_made_in() {
    let mut runtime = scene("several");
    pick(&mut runtime, "t3");
    assert_eq!(picked(&runtime), ["t2", "t3"]);
    choose_list(&mut runtime, "short");
    assert!(runtime.find("short-list").is_some());
    assert!(picked(&runtime).is_empty());
    assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
    right_click(&mut runtime, "t3");
    assert!(entries(&runtime).iter().all(|one| !one.contains('(')));
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);

    pick(&mut runtime, "t4");
    assert_eq!(picked(&runtime), ["t2", "t4"]);
    choose_list(&mut runtime, "cards");
    assert!(runtime.find("short-list").is_none());
    assert!(picked(&runtime).is_empty());
    assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
    // Another choice ends no selection.
    pick(&mut runtime, "t4");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_preference("confirmThreadDelete", false.into());
    settle(&mut runtime);
    assert_eq!(picked(&runtime), ["t2", "t4"]);
}

#[test]
fn the_list_is_chosen_in_the_settings_and_kept() {
    let mut runtime = scene("several");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    settle(&mut runtime);
    let choose = |runtime: &mut Runtime<App>, at: usize| {
        crate::appearance::click(runtime, "set-thread-list-trigger");
        settle(runtime);
        runtime.click(&format!("set-thread-list-option-{at}"));
        settle(runtime);
        let main = main_of(runtime);
        main.device().value("sidebarThreadList")
    };
    assert_eq!(choose(&mut runtime, 1), "short");
    assert!(runtime.find("short-list").is_some());
    assert_eq!(choose(&mut runtime, 0), "cards");
    assert!(runtime.find("short-list").is_none());
}

/// The app is closed and opened again on the same files.
#[test]
fn the_chosen_list_is_there_after_a_restart() {
    let folder = tempfile::tempdir().expect("a folder");
    let start = || {
        let store = Store::new(folder.path());
        let mut runtime = scene("several");
        // As the app does it for every server it shows. A scene keeps nothing.
        runtime.update(move |app, _| {
            app.main_mut().expect("main").load_preferences(store);
        });
        settle(&mut runtime);
        runtime
    };
    let mut runtime = start();
    assert!(runtime.find("short-list").is_none());
    for (at, value, short) in [(1, "short", true), (0, "cards", false)] {
        let main = runtime.state.main_mut().expect("the main screen");
        main.open_settings(Page::General);
        settle(&mut runtime);
        crate::appearance::click(&mut runtime, "set-thread-list-trigger");
        settle(&mut runtime);
        runtime.click(&format!("set-thread-list-option-{at}"));
        settle(&mut runtime);
        drop(runtime);

        runtime = start();
        assert_eq!(runtime.find("short-list").is_some(), short, "{value}");
        assert_eq!(main_of(&runtime).device().value("sidebarThreadList"), value);
    }
}

/// In the dark the open row stands out among the selected ones, in the light both are alike.
#[test]
fn a_selected_row_is_fainter_than_the_open_one_in_the_dark() {
    for (name, alike) in [
        ("short-list-picked", true),
        ("short-list-picked-dark", false),
    ] {
        let (runtime, _folder) = listed(name);
        let fill = |thread: &str| {
            let card = format!("{thread}/card");
            let mut all = runtime.elements().into_iter();
            let row = all.find(|one| one.path.ends_with(&card)).expect("a row");
            row.fill.a
        };
        let open = main_of(&runtime).thread_id().expect("a thread").to_owned();
        let selected = picked(&runtime);
        let other = selected.iter().find(|one| **one != open);
        let other = other.expect("a selected row that is not open");
        assert!(fill(other) > 0.0, "{name}");
        assert_eq!(
            fill(other).to_bits() == fill(&open).to_bits(),
            alike,
            "{name}"
        );
    }
}

#[test]
fn the_palette_changes_the_list() {
    let mut runtime = scene("several");
    for (words, short) in [
        ("Show short thread list", true),
        ("Show thread list as cards", false),
    ] {
        crate::palette::chord(&mut runtime);
        crate::enter_text(&mut runtime, words);
        runtime.key(rune::KeyEvent::from(rune::Key::Enter));
        settle(&mut runtime);
        assert_eq!(runtime.find("short-list").is_some(), short, "{words}");
        assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
    }
}

/// A closed section shows the open thread's row alone, and what is opened and closed there changes nothing of the cards.
#[test]
fn a_closed_section_shows_the_open_thread_and_stays_closed() {
    let mut runtime = scene("several");
    let shelves = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        (main.working_open, main.snoozed_open, main.settled_open)
    };
    let before = shelves(&runtime);
    choose_list(&mut runtime, "short");
    assert!(!threads(&runtime).contains(&"t6".to_owned()));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread("t6");
    settle(&mut runtime);
    assert!(threads(&runtime).contains(&"t6".to_owned()));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread("t2");
    settle(&mut runtime);
    assert!(!threads(&runtime).contains(&"t6".to_owned()));
    runtime.click("section-Settled");
    settle(&mut runtime);
    assert!(threads(&runtime).contains(&"t6".to_owned()));
    assert_eq!(shelves(&runtime), before);
    choose_list(&mut runtime, "cards");
    assert!(runtime.find("t6/card").is_none());
}

/// Presses a button of a row with the pointer, which rests on the row first.
fn press_on(runtime: &mut Runtime<App>, row: &str, button: &str) {
    let ending = format!("{row}/card");
    let elements = runtime.elements();
    let found = elements
        .iter()
        .find(|one| one.path.contains(&ending) && one.path.ends_with(&format!("/{button}")));
    let found = found.unwrap_or_else(|| panic!("no {button} on {row}"));
    let [x, y, w, h] = found.rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(x, y);
    wait_out_a_double_click(runtime);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn wait_out_the_guard(runtime: &mut Runtime<App>) {
    LATER.set(LATER.get() + 600);
    runtime.update(|_, _| ());
    settle(runtime);
}

#[test]
fn a_row_that_a_server_just_moved_takes_no_button_for_half_a_second() {
    for button in ["row-settle", "row-snooze"] {
        let (mut runtime, _folder) = listed("short-list");
        runtime.state.shift_guard = true;
        let before = rect(&runtime, "t6");
        assert!(rect(&runtime, "t3")[1] < before[1], "t3 stands above it");
        change(&mut runtime, |threads| threads.retain(|row| row.id != "t3"));
        assert!(rect(&runtime, "t6")[1] < before[1], "it has moved");
        press_on(&mut runtime, "t6", button);
        assert!(commands(&runtime).is_empty(), "{button}");
        assert!(entries(&runtime).is_empty(), "{button}");
        wait_out_the_guard(&mut runtime);
        press_on(&mut runtime, "t6", button);
        if button == "row-settle" {
            assert_eq!(commands(&runtime), [command("thread.settle", "t6")]);
        } else {
            assert!(!entries(&runtime).is_empty(), "the times to snooze to");
        }
    }
}

#[test]
fn a_row_that_a_server_just_moved_is_not_pulled_over_others_either() {
    let (mut runtime, _folder) = listed("short-list");
    runtime.state.shift_guard = true;
    let before = rect(&runtime, "t6");
    change(&mut runtime, |threads| threads.retain(|row| row.id != "t3"));
    assert!(rect(&runtime, "t6")[1] < before[1], "it has moved");
    let pull = |runtime: &mut Runtime<App>| {
        let [x, y, w, h] = rect(runtime, "t6");
        let middle = [x + w / 2.0, y + h / 2.0];
        runtime.pointer_move(middle[0], middle[1]);
        wait_out_a_double_click(runtime);
        let elements = runtime.elements().into_iter();
        let mut buttons = elements.filter(|one| one.path.contains("t6/card"));
        let button = buttons.find(|one| one.path.ends_with("/row-settle"));
        let [x, y, w, h] = button.expect("its button").rect;
        runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        // Within the row: it alone is marked.
        runtime.pointer_move(x - 20.0, y + h / 2.0);
        settle(runtime);
        let marked = { runtime.elements().into_iter() }.any(|one| one.path.ends_with("/verb"));
        runtime.pointer_up(x - 20.0, y + h / 2.0);
        settle(runtime);
        marked
    };
    assert!(!pull(&mut runtime));
    assert!(commands(&runtime).is_empty());
    wait_out_the_guard(&mut runtime);
    assert!(pull(&mut runtime));
    assert_eq!(commands(&runtime), [command("thread.settle", "t6")]);
}

#[test]
fn a_draft_that_a_server_just_moved_is_not_discarded() {
    let (mut runtime, _folder) = listed("short-list");
    runtime.state.shift_guard = true;
    let all = names(&runtime);
    let at = all.iter().position(|one| one == "section-Drafts");
    let draft = all[at.expect("the drafts") + 1].clone();
    let before = rect(&runtime, &draft);
    change(&mut runtime, |threads| {
        threads.retain(|row| !matches!(row.id.as_str(), "t1" | "t20"));
    });
    assert_ne!(rect(&runtime, &draft)[1], before[1], "it has moved");
    press_on(&mut runtime, &draft, "draft-discard");
    assert!(names(&runtime).contains(&draft));
    wait_out_the_guard(&mut runtime);
    press_on(&mut runtime, &draft, "draft-discard");
    assert!(!names(&runtime).contains(&draft));
}

/// No server says that a snooze is over: the rows that make room for the thread are guarded too.
#[test]
fn a_thread_that_wakes_guards_the_rows_it_moves() {
    let (mut runtime, _folder) = listed("short-list");
    runtime.state.shift_guard = true;
    assert_eq!(section_of(&runtime, "t21"), "section-Snoozed");
    let before = threads(&runtime);
    LATER.set(24 * 60 * 60 * 1000);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert_ne!(section_of(&runtime, "t21"), "section-Snoozed");
    let after = threads(&runtime);
    let open = main_of(&runtime).thread_id().map(str::to_owned);
    let place = |all: &[String], thread: &str| all.iter().position(|one| one == thread);
    let moved = after
        .iter()
        .find(|one| place(&before, one) != place(&after, one) && Some(*one) != open.as_ref());
    let moved = moved.expect("a row that has moved").clone();
    let press = |runtime: &mut Runtime<App>| {
        let [x, y, w, h] = rect(runtime, &moved);
        let (x, y) = (x + w / 3.0, y + h / 2.0);
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(runtime);
    };
    press(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id().map(str::to_owned), open);
    wait_out_the_guard(&mut runtime);
    press(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some(moved.as_str()));
}

fn tab_until(runtime: &mut Runtime<App>, ending: &str) {
    for _ in 0..200 {
        stroke(runtime, PhysicalKeyCode::Tab, false);
        let mut elements = runtime.elements().into_iter();
        if elements.any(|one| one.focused && one.path.ends_with(ending)) {
            return;
        }
    }
    panic!("Tab never reaches {ending}");
}

/// The keyboard stops at a row and then at its buttons; Return and Space on a button are the
/// button's alone.
#[test]
fn the_keyboard_opens_a_row_and_presses_its_buttons() {
    for code in [PhysicalKeyCode::Enter, PhysicalKeyCode::Space] {
        let (mut runtime, _folder) = listed("short-list");
        tab_until(&mut runtime, "/t6/card");
        stroke(&mut runtime, code, false);
        assert_eq!(main_of(&runtime).thread_id(), Some("t6"));
        open_first(&mut runtime, "t12");
        tab_until(&mut runtime, "/row-settle");
        let elements = runtime.elements();
        let focused = elements.iter().find(|one| one.focused).expect("a button");
        let mut parts = focused.path.split('/');
        let thread = parts.find(|part| part.starts_with('t') && part[1..].parse::<u8>().is_ok());
        let thread = thread.expect("its row").to_owned();
        stroke(&mut runtime, code, false);
        assert_eq!(commands(&runtime), [command("thread.settle", &thread)]);
        assert_eq!(main_of(&runtime).thread_id(), Some("t12"));
    }
}

#[test]
fn a_double_press_renames_the_thread_and_does_no_more() {
    let (mut runtime, _folder) = short_in("short-list", SIZE, || scenes::NOW);
    let [x, y, _, h] = rect(&runtime, "t6");
    let (x, y) = (x + 60.0, y + h / 3.0);
    runtime.pointer_move(x, y);
    for _ in 0..2 {
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(crate::FRAME);
    }
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(main.thread_id(), Some("t6"));
    assert!(main.renaming().is_some_and(|it| it.thread == "t6"));
    assert!(commands(&runtime).is_empty());
}

/// The search is a button in the first row, and a field there while it is used.
#[test]
fn the_search_opens_in_the_first_row() {
    let (mut runtime, _folder) = listed("short-list");
    let there = |runtime: &Runtime<App>, key: &str| runtime.find(key).is_some();
    let press = |runtime: &mut Runtime<App>, key: &str| {
        runtime.click(key);
        settle(runtime);
    };
    let escape = |runtime: &mut Runtime<App>| {
        runtime.key(rune::KeyEvent::from(rune::Key::Escape));
        settle(runtime);
    };
    assert!(there(&runtime, "new-thread") && !there(&runtime, "search"));
    press(&mut runtime, "open-search");
    assert!(there(&runtime, "search") && !there(&runtime, "new-thread"));
    assert!(there(&runtime, "short-list"), "the threads stay");
    escape(&mut runtime);
    assert!(there(&runtime, "new-thread") && !there(&runtime, "search"));

    // One Escape empties the field, keeps the words and closes it.
    press(&mut runtime, "open-search");
    crate::enter_text(&mut runtime, "tide");
    assert!(there(&runtime, "found"));
    escape(&mut runtime);
    assert!(there(&runtime, "short-list") && !there(&runtime, "search"));

    press(&mut runtime, "open-search");
    press(&mut runtime, "recent-menu-trigger");
    press(&mut runtime, "recent-menu-0");
    assert_eq!(main_of(&runtime).search.text, "tide");
    assert!(there(&runtime, "found"));
    // A result was opened, and the keyboard is in the message.
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    press(&mut runtime, "clear-search");
    crate::enter_text(&mut runtime, "n");
    assert_eq!(main_of(&runtime).search.text, "n");
    press(&mut runtime, "clear-search");
    assert!(there(&runtime, "search"), "the cross leaves it open");
    press(&mut runtime, "recent-menu-trigger");
    press(&mut runtime, "recent-menu-clear");
    assert!(there(&runtime, "search") && !there(&runtime, "recent-menu-trigger"));
}

/// The menu of the last searches is gone when its row is: it does not come up over the cards.
#[test]
fn the_last_searches_close_with_the_sidebar() {
    let (mut runtime, _folder) = listed("short-list");
    runtime.click("open-search");
    settle(&mut runtime);
    crate::enter_text(&mut runtime, "tide");
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    for cards in [false, true] {
        runtime.click("open-search");
        settle(&mut runtime);
        runtime.click("recent-menu-trigger");
        settle(&mut runtime);
        assert!(runtime.find("recent-menu-0").is_some(), "it is open");
        runtime.state.main_mut().expect("main").sidebar_hidden = true;
        settle(&mut runtime);
        if cards {
            choose_list(&mut runtime, "cards");
        }
        runtime.state.main_mut().expect("main").sidebar_hidden = false;
        settle(&mut runtime);
        assert_eq!(runtime.find("short-list").is_none(), cards);
        assert!(runtime.find("recent-menu-0").is_none(), "cards: {cards}");
    }
}
