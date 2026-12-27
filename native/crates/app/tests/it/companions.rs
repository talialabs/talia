//! What stands beside a conversation as tabs of its own, terminals below it and the rest right of
//! it: where it opens, and that it goes and comes with its thread.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::app::changes::Scope;
use talia_native::app::right::Surface;
use talia_native::icons;

use crate::pulls::press;
use crate::window::main_of;
use crate::{beside, scene, settle};

fn command(runtime: &mut Runtime<App>, letter: char) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    let key = Key::Command(letter);
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn open(runtime: &mut Runtime<App>, thread: &str) {
    runtime.update(|app, _| app.main_mut().expect("main").open_thread(thread));
    settle(runtime);
}

/// A terminal below the open thread, by its id.
fn terminal(runtime: &mut Runtime<App>) -> String {
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(runtime);
    held(runtime).expect("a terminal")
}

fn held(runtime: &Runtime<App>) -> Option<String> {
    main_of(runtime).held_terminal().map(str::to_owned)
}

/// What each pane shows: a thread, and which of its terminals instead of the conversation.
fn shown(runtime: &Runtime<App>) -> Vec<(String, Option<String>)> {
    let main = main_of(runtime);
    let shows = |main: &talia_native::app::Main| {
        let thread = main.thread_id().unwrap_or_default().to_owned();
        (thread, main.held_terminal().map(str::to_owned))
    };
    let panes = main.panes().into_iter();
    panes
        .filter_map(|pane| main.with_pane(pane, shows))
        .collect()
}

/// The rectangle of what has this key.
fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let elements = runtime.elements();
    let found = { elements.iter() }.find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

#[test]
fn a_terminal_opens_below_its_thread_with_the_keyboard() {
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    command(&mut runtime, 'j');
    let id = held(&runtime).expect("a terminal");
    let below = Some(id.clone());
    assert_eq!(shown(&runtime), [(thread.clone(), None), (thread, below)]);
    // The conversation stays, with its field, above it.
    let [_, field, _, high] = rect(&runtime, "message");
    let [_, screen, _, _] = rect(&runtime, &format!("screen:{id}"));
    assert!(field + high <= screen, "{field} {high} {screen}");
    let elements = runtime.elements();
    let focused = elements
        .iter()
        .find(|one| one.focused)
        .expect("the keyboard");
    assert!(focused.path.contains(&id), "{}", focused.path);
}

#[test]
fn the_terminals_go_with_their_thread_and_come_back_with_it() {
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let first = terminal(&mut runtime);
    let second = terminal(&mut runtime);
    assert_ne!(first, second);
    let before = shown(&runtime);
    assert_eq!(before.len(), 2);

    // A click in the list, while a terminal has the keyboard, is about the conversation.
    open(&mut runtime, "t2");
    assert_eq!(shown(&runtime), [("t2".to_owned(), None)]);
    open(&mut runtime, &thread);
    let after = shown(&runtime);
    assert_eq!(after.len(), 2);
    assert_eq!(after[0], (thread.clone(), None));
    assert_eq!(after[1].0, thread);
    let main = main_of(&runtime);
    assert_eq!(main.held_terminal(), None, "the conversation is worked for");
    let below = main.panes()[1];
    let count = main.with_pane(below, |main| {
        main.tab_pane().map_or(0, |pane| pane.tabs.len())
    });
    assert_eq!(count, Some(2));
}

#[test]
fn hidden_terminals_stand_behind_the_conversation() {
    let mut runtime = scene("tools");
    let id = terminal(&mut runtime);
    runtime.click("message");
    settle(&mut runtime);
    command(&mut runtime, 'j');
    let main = main_of(&runtime);
    assert_eq!(main.panes().len(), 1);
    assert_eq!(main.held_terminal(), None);
    assert_eq!(main.tab_pane().expect("tabs").tabs.len(), 2);
    command(&mut runtime, 'j');
    assert_eq!(main_of(&runtime).panes().len(), 2);
    assert_eq!(held(&runtime), Some(id));
}

/// Opens something of the open thread, for the user.
fn surface(runtime: &mut Runtime<App>, surface: Surface) {
    runtime.update(|app, _| app.main_mut().expect("main").open_surface(surface));
    settle(runtime);
}

fn file(path: &str) -> Surface {
    Surface::File(path.to_owned())
}

/// The column of the pane with the keyboard, from the left, and how many there are.
fn column(runtime: &Runtime<App>) -> (usize, usize) {
    let main = main_of(runtime);
    let columns = main.pane_columns();
    let here = |column: &talia_native::app::tabs::PaneColumn| {
        column.panes.iter().any(|(pane, _)| *pane == main.pane())
    };
    (
        columns.iter().position(here).expect("a column"),
        columns.len(),
    )
}

#[test]
fn a_diff_opens_right_of_its_thread_and_the_next_things_in_that_pane() {
    let mut runtime = scene("tools");
    surface(&mut runtime, Surface::Diff);
    assert_eq!(column(&runtime), (1, 2));
    surface(&mut runtime, file("src/signal.rs"));
    assert_eq!(column(&runtime), (1, 2));
    assert_eq!(beside::tabs(&runtime), ["diff", "file:src/signal.rs"]);
    // From the conversation too, and what is there is gone to.
    runtime.click("message");
    settle(&mut runtime);
    surface(&mut runtime, Surface::Diff);
    assert_eq!(column(&runtime), (1, 2));
    assert_eq!(beside::shown(&runtime), ["diff"]);
}

#[test]
fn a_terminal_stays_below_and_the_diff_beside() {
    let mut runtime = scene("tools");
    surface(&mut runtime, Surface::Diff);
    let id = terminal(&mut runtime);
    assert_eq!(column(&runtime), (0, 2));
    assert_eq!(beside::shown(&runtime), ["diff"]);
    // In the terminal the key of the changes means something else (`terminal.split`).
    runtime.click(&format!("screen:{id}"));
    settle(&mut runtime);
    command(&mut runtime, 'd');
    assert_eq!(beside::shown(&runtime), ["diff"]);
    assert!(
        shown(&runtime)
            .iter()
            .any(|(_, of)| of.as_ref() == Some(&id))
    );
}

#[test]
fn what_the_user_put_away_stays_away() {
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    surface(&mut runtime, Surface::Diff);
    surface(&mut runtime, file("src/signal.rs"));
    beside::toggle(&mut runtime);
    assert!(beside::tabs(&runtime).is_empty());
    open(&mut runtime, "t2");
    open(&mut runtime, &thread);
    assert!(beside::tabs(&runtime).is_empty());
    beside::toggle(&mut runtime);
    assert_eq!(beside::tabs(&runtime), ["diff", "file:src/signal.rs"]);
    assert_eq!(beside::shown(&runtime), ["file:src/signal.rs"]);
}

#[test]
fn beside_two_threads_the_panel_is_of_the_one_that_is_worked_in() {
    let mut runtime = scene("beside-streaming");
    let threads: Vec<_> = shown(&runtime).into_iter().map(|(id, _)| id).collect();
    for thread in &threads {
        open(&mut runtime, thread);
        surface(&mut runtime, file(&format!("{thread}.rs")));
        assert_eq!(beside::shown(&runtime), [format!("file:{thread}.rs")]);
        assert_eq!(column(&runtime), (2, 3));
    }
    // A press in the other conversation brings what is its own.
    for thread in &threads {
        open(&mut runtime, thread);
        assert_eq!(beside::shown(&runtime), [format!("file:{thread}.rs")]);
        let main = main_of(&runtime);
        assert_eq!(main.thread_id(), Some(thread.as_str()));
        let both = shown(&runtime).into_iter().map(|(id, _)| id);
        let both: std::collections::BTreeSet<_> = both.collect();
        assert_eq!(both.len(), 2, "{both:?}");
        surface(&mut runtime, Surface::Diff);
    }
    // A scope that is chosen for one is not the other's.
    main_do(&mut runtime, |main| main.choose_scope(Scope::Turn(Some(1))));
    let chosen = main_of(&runtime).diff_scope();
    open(&mut runtime, &threads[0]);
    main_do(&mut runtime, |main| main.open_surface(Surface::Diff));
    assert_ne!(main_of(&runtime).diff_scope(), chosen);
    open(&mut runtime, &threads[1]);
    main_do(&mut runtime, |main| main.open_surface(Surface::Diff));
    assert_eq!(main_of(&runtime).diff_scope(), chosen);
}

#[test]
fn a_closed_file_is_opened_again_and_a_closed_terminal_is_not() {
    let mut runtime = scene("tools");
    surface(&mut runtime, Surface::Diff);
    surface(&mut runtime, file("src/signal.rs"));
    command(&mut runtime, 'w');
    assert_eq!(beside::tabs(&runtime), ["diff"]);
    let reopen = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            app.main_mut().expect("main").reopen_tab();
        });
        settle(runtime);
    };
    reopen(&mut runtime);
    assert_eq!(beside::shown(&runtime), ["file:src/signal.rs"]);

    let id = terminal(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.close_surface(&format!("terminal:{id}"));
    });
    settle(&mut runtime);
    runtime.click("close-confirm");
    settle(&mut runtime);
    reopen(&mut runtime);
    assert_eq!(held(&runtime), None);
}

/// What an agent opens never takes the keyboard from the user.
#[test]
fn a_page_the_agent_opens_waits_behind_what_is_shown() {
    let mut runtime = scene("browser");
    let before = beside::shown(&runtime);
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    runtime.click("message");
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.add_surface(&thread, &Surface::Browser("tab-9".to_owned()));
    });
    settle(&mut runtime);
    assert_eq!(beside::shown(&runtime), before);
    assert!(beside::tab(&runtime, "browser:tab-9").is_some());
    assert_eq!(main_of(&runtime).surface(), None, "the conversation has it");
}

#[test]
fn a_terminal_with_the_keyboard_leaves_the_app_its_keys() {
    let mut runtime = scene("tools");
    command(&mut runtime, 'j');
    let first = held(&runtime).expect("a terminal");
    let focused = |runtime: &Runtime<App>, id: &str| {
        let elements = runtime.elements();
        let focused = elements.iter().find(|one| one.focused);
        focused.is_some_and(|one| one.path.contains(id))
    };
    assert!(focused(&runtime, &first));
    // Also off a Mac, where Control with a letter is otherwise the shell's.
    command(&mut runtime, 'n');
    let second = held(&runtime).expect("another terminal");
    assert_ne!(first, second);
    assert!(focused(&runtime, &second));
    command(&mut runtime, 'j');
    assert_eq!(held(&runtime), None);
    assert_eq!(main_of(&runtime).panes().len(), 1);
}

#[test]
fn a_terminal_beside_another_thread_leaves_that_one_alone() {
    let mut runtime = scene("beside-streaming");
    let before = shown(&runtime);
    assert_eq!(before.len(), 2);
    let id = terminal(&mut runtime);
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let after = shown(&runtime);
    assert_eq!(after.len(), 3);
    assert!(before.iter().all(|one| after.contains(one)), "{after:?}");
    assert!(after.contains(&(thread, Some(id))));
    assert_eq!(main_of(&runtime).pane_columns().len(), 2);
}

/// Its shell goes on.
#[test]
fn a_terminal_goes_with_the_conversation_that_is_closed_and_comes_back() {
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let id = terminal(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let talk = main.panes()[0];
        let tab = main.with_pane(talk, |main| main.tab_pane()?.active.clone());
        main.close_tab(&tab.flatten().expect("the thread's tab"));
    });
    settle(&mut runtime);
    assert!(runtime.find("close-confirm").is_none());
    assert_eq!(main_of(&runtime).panes().len(), 1);
    assert_eq!(held(&runtime), None);
    open(&mut runtime, &thread);
    let both = [(thread.clone(), None), (thread, Some(id))];
    assert_eq!(shown(&runtime), both);
}

/// The key is heard in the field of the conversation, whose pane is worked for while it is done.
#[test]
fn what_a_key_opens_beside_a_conversation_gets_the_keyboard() {
    let mut runtime = scene("tools");
    runtime.click("message");
    settle(&mut runtime);
    command(&mut runtime, 'd');
    assert_eq!(main_of(&runtime).surface(), Some(&Surface::Diff));
    // And back, which leaves the diff where it is.
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    open(&mut runtime, &thread);
    assert_eq!(main_of(&runtime).surface(), None);
    assert_eq!(beside::shown(&runtime), ["diff"]);
}

#[test]
fn what_is_said_in_a_pane_without_a_field_is_said_at_the_message() {
    let mut runtime = scene("tools");
    surface(&mut runtime, Surface::Diff);
    runtime.update(|app, _| {
        app.main_mut().expect("main").notice = Some("It did not work".to_owned());
    });
    settle(&mut runtime);
    let said = |main: &talia_native::app::Main| main.notice.clone();
    assert_eq!(main_of(&runtime).notice, None);
    let there = beside::talk(&runtime, said);
    assert_eq!(there.as_deref(), Some("It did not work"));
}

/// t1 of the Lighthouse has its changes beside it, t2 of the Harbour map a terminal below it. t1
/// is open, or t2.
fn two_projects(open_one: &str) -> (Runtime<App>, String) {
    let mut runtime = scene("tools");
    surface(&mut runtime, Surface::Diff);
    open(&mut runtime, "t2");
    let drawer = terminal(&mut runtime);
    runtime.click("message");
    settle(&mut runtime);
    open(&mut runtime, "t1");
    open(&mut runtime, open_one);
    stands(&runtime, open_one, &drawer);
    (runtime, drawer)
}

/// The thread is open with what is its own, and with nothing of the other one.
fn stands(runtime: &Runtime<App>, thread: &str, drawer: &str) {
    let own = |id: &str| id.to_owned();
    let expected = match thread {
        "t1" => vec![(own("t1"), None), (own("t1"), None)],
        _ => vec![(own("t2"), None), (own("t2"), Some(own(drawer)))],
    };
    assert_eq!(shown(runtime), expected);
    let beside: &[&str] = if thread == "t1" { &["diff"] } else { &[] };
    assert_eq!(beside::shown(runtime), beside);
    let main = main_of(runtime);
    assert_eq!(main.thread_id(), Some(thread));
    assert_eq!(main.held(), None, "the conversation is worked for");
}

fn main_do(runtime: &mut Runtime<App>, run: impl Fn(&mut talia_native::app::Main)) {
    runtime.update(|app, _| run(app.main_mut().expect("main")));
    settle(runtime);
}

#[test]
fn a_thread_chosen_with_a_page_in_front_brings_its_own_and_the_other_ones_go() {
    type Way = fn(&mut Runtime<App>, &str);
    let ways: [(&str, Way); 4] = [
        ("the list", |runtime, thread| {
            main_do(runtime, |main| main.open_row(thread));
        }),
        ("a notification", |runtime, thread| {
            main_do(runtime, |main| main.open_told(thread));
        }),
        ("the number of the thread", |runtime, thread| {
            let order = main_of(runtime).listed_order();
            match order.iter().position(|one| one == thread) {
                Some(at) => {
                    let number = u32::try_from(at + 1).expect("a small number");
                    command(runtime, char::from_digit(number, 10).expect("a digit"));
                }
                // The thread on the folded shelf has no number.
                None => open(runtime, thread),
            }
        }),
        ("the palette", |runtime, thread| {
            command(runtime, 'k');
            let words = if thread == "t1" { "fog" } else { "buoys" };
            for letter in words.chars() {
                runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
            }
            settle(runtime);
            runtime.key(KeyEvent::from(Key::Enter));
            settle(runtime);
        }),
    ];
    for (name, choose) in ways {
        for front in ["a page", "a new tab"] {
            println!("{name}, {front}");
            let (mut runtime, drawer) = two_projects("t1");
            for thread in ["t2", "t1", "t2"] {
                if front == "a page" {
                    press(&mut runtime, "open-issues");
                } else {
                    beside::new_tab(&mut runtime);
                }
                choose(&mut runtime, thread);
                // From the list it comes with the tab that was in front there.
                if main_of(&runtime).page().is_some() {
                    beside::open_conversation(&mut runtime);
                }
                stands(&runtime, thread, &drawer);
            }
        }
    }
}

#[test]
fn the_ways_back_from_a_page_bring_what_stood_beside_the_thread() {
    let (mut runtime, drawer) = two_projects("t1");
    // The way back from a page that was opened with the other thread.
    press(&mut runtime, "open-issues");
    // Meanwhile the thread's own stay beside the page.
    assert_eq!(beside::shown(&runtime), ["diff"]);
    main_do(&mut runtime, |main| main.open_row("t2"));
    press(&mut runtime, "open-issues");
    press(&mut runtime, "page-back");
    stands(&runtime, "t2", &drawer);
    // It comes back with its page in front.
    main_do(&mut runtime, |main| main.open_row("t1"));
    press(&mut runtime, "page-back");
    stands(&runtime, "t1", &drawer);
    // The next thread by its key, from the page.
    press(&mut runtime, "open-issues");
    main_do(&mut runtime, |main| assert!(main.step_thread(false)));
    let first = main_of(&runtime).thread_id().expect("a thread").to_owned();
    assert!(["t1", "t2"].contains(&&*first), "{first}");
    stands(&runtime, &first, &drawer);
}

#[test]
fn what_was_put_away_stays_away_past_a_page_too() {
    let (mut runtime, drawer) = two_projects("t1");
    beside::toggle(&mut runtime);
    press(&mut runtime, "open-issues");
    open(&mut runtime, "t2");
    stands(&runtime, "t2", &drawer);
    press(&mut runtime, "open-issues");
    open(&mut runtime, "t1");
    assert_eq!(shown(&runtime), [("t1".to_owned(), None)]);
}

/// A file of a message is a surface as any other.
#[test]
fn a_file_of_a_message_opens_beside_it_and_comes_back() {
    let mut runtime = scene("tools");
    let attachment = Surface::Attachment {
        id: "f1".to_owned(),
        name: "tide-notes.md".to_owned(),
    };
    assert_eq!(
        Surface::read(&attachment.id(), attachment.more().as_ref()),
        Some(attachment)
    );
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_attachment("f1", "tide-notes.md");
    });
    settle(&mut runtime);
    assert_eq!(beside::shown(&runtime), ["attachment:f1"]);
    let main = main_of(&runtime);
    assert!(main.opened_attachment("f1").is_some(), "it is asked for");
    beside::toggle(&mut runtime);
    beside::toggle(&mut runtime);
    assert_eq!(beside::shown(&runtime), ["attachment:f1"]);
    runtime.click(&beside::cross(&runtime, "attachment:f1"));
    settle(&mut runtime);
    assert!(beside::tabs(&runtime).is_empty());
    assert!(main_of(&runtime).opened_attachment("f1").is_none());
}

/// How wide the column beside the conversation is, as a share of the window.
fn beside_width(runtime: &Runtime<App>) -> f32 {
    let columns = main_of(runtime).pane_columns();
    assert_eq!(columns.len(), 2, "a column beside");
    columns[1].width
}

/// Drags the edge between the conversation and what stands beside it to the left.
fn widen_beside(runtime: &mut Runtime<App>, by: f32) {
    let edge = main_of(runtime).pane_columns()[0].id.clone();
    let face = format!("edge:{edge}/face");
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(&face));
    let [x, y, w, h] = found.expect("an edge").rect;
    let from = [x + w / 2.0, y + h / 2.0];
    crate::drag::drag(runtime, from, [from[0] - by, from[1]]);
}

fn share_widths(runtime: &mut Runtime<App>, on: bool) {
    runtime.update(move |app, _| app.set_look("sharedPanelWidth", on.into()));
    settle(runtime);
}

#[test]
fn what_stands_beside_has_a_width_in_each_thread_or_one_for_all() {
    let mut runtime = scene("tools");
    let first = main_of(&runtime).thread_id().expect("a thread").to_owned();
    surface(&mut runtime, Surface::Diff);
    let start = beside_width(&runtime);
    // Not half of the room: the web app gives it 45 of 100.
    assert!((start - 0.45).abs() < 0.002, "{start}");
    widen_beside(&mut runtime, 120.0);
    let wide = beside_width(&runtime);
    assert!(wide > start + 0.07, "{wide} {start}");
    let same = |one: f32, other: f32| (one - other).abs() < 0.002;
    // Each its own, as it starts: the next thread's is as wide as at first.
    open(&mut runtime, "t2");
    surface(&mut runtime, Surface::Diff);
    let now = beside_width(&runtime);
    assert!(same(now, start), "{now} {start}");
    open(&mut runtime, &first);
    let now = beside_width(&runtime);
    assert!(same(now, wide), "{now} {wide}");

    // One for all: what one is given the other has.
    share_widths(&mut runtime, true);
    let points = 120.0 / (wide - start);
    let by = 60.0 - (beside_width(&runtime) - start) * points;
    widen_beside(&mut runtime, by);
    let shared = beside_width(&runtime);
    assert!((shared - wide).abs() > 0.03, "{shared} {wide}");
    open(&mut runtime, "t2");
    let now = beside_width(&runtime);
    assert!(same(now, shared), "{now} {shared}");

    // Switched off again, each has what it had.
    share_widths(&mut runtime, false);
    let now = beside_width(&runtime);
    assert!(same(now, start), "{now} {start}");
    open(&mut runtime, &first);
    let now = beside_width(&runtime);
    assert!(same(now, wide), "{now} {wide}");
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn columns(runtime: &Runtime<App>) -> usize {
    main_of(runtime).pane_columns().len()
}

/// Empty, the side pane offers what can be opened there, each with its letter; what is chosen takes
/// its place, and the conversation is in sight all along.
#[test]
fn the_side_pane_opens_empty_and_its_letters_open_something_there() {
    let letter = |letter: &str| KeyEvent::from(Key::Text(letter.to_owned()));
    for (key, surface) in [("d", "diff"), ("f", "files")] {
        let mut runtime = scene("tools");
        click(&mut runtime, "panel-toggle");
        assert_eq!(columns(&runtime), 2);
        for offered in ["t", "f", "d"] {
            let row = format!("open:{offered}");
            assert!(runtime.find(&row).is_some(), "{offered}");
        }
        assert!(beside::tabs(&runtime).is_empty());
        runtime.key(letter(key));
        settle(&mut runtime);
        assert_eq!(beside::shown(&runtime), [surface]);
        assert!(runtime.find("open:t").is_none());
        assert_eq!(columns(&runtime), 2);
        assert!(runtime.find("message").is_some(), "the conversation");
    }
    // The button that opened it puts it away.
    let mut runtime = scene("tools");
    click(&mut runtime, "panel-toggle");
    click(&mut runtime, "panel-toggle");
    assert_eq!(columns(&runtime), 1);
    assert!(runtime.find("open:t").is_none());
}

/// The pointer finds them where they were: whatever stands beside, and when it fills the window.
#[test]
fn the_buttons_of_the_corner_stay_where_they_are() {
    let mut runtime = scene("tools");
    let places = |runtime: &Runtime<App>| {
        ["details-toggle", "terminal-toggle", "panel-toggle"].map(|key| rect(runtime, key))
    };
    // The card is the conversation's, which is not to be seen then.
    let filled = |runtime: &Runtime<App>| {
        assert!(runtime.find("details-toggle").is_none());
        ["terminal-toggle", "panel-toggle"].map(|key| rect(runtime, key))
    };
    let closed = places(&runtime);
    assert!(runtime.find("panel-fill").is_none());
    click(&mut runtime, "panel-toggle");
    assert_eq!(places(&runtime), closed);
    click(&mut runtime, "panel-fill");
    assert!(main_of(&runtime).is_filled());
    assert_eq!(filled(&runtime)[..], closed[1..]);
    click(&mut runtime, "panel-fill");
    assert!(!main_of(&runtime).is_filled());
    assert_eq!(places(&runtime), closed);
}

#[test]
fn the_terminal_button_of_the_corner_says_terminal_wherever_the_terminal_is() {
    let says_terminal = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        elements.iter().any(|one| {
            one.path.split('/').any(|part| part == "terminal-toggle")
                && one.key.as_deref() == Some(icons::TERMINAL.name)
        })
    };
    let mut runtime = scene("tools");
    assert!(says_terminal(&runtime), "none is open");
    terminal(&mut runtime);
    assert!(says_terminal(&runtime), "below the conversation");

    let mut runtime = scene("tools");
    click(&mut runtime, "panel-toggle");
    click(&mut runtime, "open:t");
    assert!(held(&runtime).is_some(), "a terminal");
    assert!(says_terminal(&runtime), "in the side pane");
}

/// Another tab of the thread is behind the conversation in its pane: a file still opens beside it.
#[test]
fn a_file_opens_beside_the_conversation_of_a_thread_with_another_tab() {
    let mut runtime = scene("tools");
    surface(&mut runtime, Surface::Diff);
    beside::lay_over_conversation(&mut runtime, "diff");
    beside::open_conversation(&mut runtime);
    assert_eq!(columns(&runtime), 1);
    surface(&mut runtime, file("src/chart.rs"));
    assert_eq!(columns(&runtime), 2);
    assert!(runtime.find("message").is_some(), "the conversation");
    assert_eq!(beside::shown(&runtime), [file("src/chart.rs").id()]);
}

/// A terminal chosen in the side pane belongs there: it goes and comes with it and not with those
/// below the conversation.
#[test]
fn a_terminal_of_the_side_pane_goes_and_comes_with_it() {
    let mut runtime = scene("tools");
    click(&mut runtime, "panel-toggle");
    click(&mut runtime, "open:t");
    let id = held(&runtime).expect("a terminal");
    assert_eq!(columns(&runtime), 2);
    click(&mut runtime, "panel-toggle");
    assert_eq!(shown(&runtime).len(), 1);
    click(&mut runtime, "panel-toggle");
    assert_eq!(columns(&runtime), 2);
    assert_eq!(shown(&runtime)[1].1, Some(id));
}

/// From a tab to the panel and back by what is on the tab and on top of the panel: it is the same
/// terminal all along, and both can be there at once.
#[test]
fn a_window_goes_to_the_side_panel_and_back_as_it_is() {
    let mut runtime = scene("tools");
    beside::new_tab(&mut runtime);
    click(&mut runtime, "open:t");
    let id = held(&runtime).expect("a terminal");
    assert_eq!(columns(&runtime), 1);
    click(&mut runtime, "to-panel");
    assert_eq!(columns(&runtime), 2);
    assert_eq!(held(&runtime).as_ref(), Some(&id));
    assert!(runtime.find("message").is_some(), "the conversation");
    // Another one in a tab leaves it there.
    runtime.click("message");
    settle(&mut runtime);
    beside::new_tab(&mut runtime);
    click(&mut runtime, "open:f");
    assert_eq!(beside::shown(&runtime), ["files"]);
    assert_eq!(columns(&runtime), 2);
    click(&mut runtime, "to-tab");
    assert_eq!(columns(&runtime), 1);
    assert_eq!(held(&runtime), Some(id));
    assert!(runtime.find("close-confirm").is_none());
}

/// The message field is not in sight behind a file, so the thread's row says that something waits
/// in it, until the conversation is there again.
#[test]
fn a_file_added_to_the_chat_it_covers_shows_as_an_unsent_draft() {
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    surface(&mut runtime, file("src/lamp.rs"));
    click(&mut runtime, "to-tab");
    assert!(runtime.find("message").is_none(), "the file covers it");
    assert!(!main_of(&runtime).unsent_mark(&thread, true));
    click(&mut runtime, "file-add");
    assert!(main_of(&runtime).unsent_mark(&thread, true));
    beside::open_conversation(&mut runtime);
    assert!(runtime.find("message").is_some(), "the conversation");
    assert!(!main_of(&runtime).unsent_mark(&thread, true));
}

/// Shift is for the other place, with a letter as with a click, and so is the small button.
#[test]
fn a_new_tab_opens_things_in_the_side_panel_with_shift() {
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    let mut runtime = scene("tools");
    beside::new_tab(&mut runtime);
    let key = Key::Text("F".to_owned());
    runtime.key(KeyEvent { key, mods: shift });
    settle(&mut runtime);
    assert_eq!(beside::shown(&runtime), ["files"]);
    assert_eq!(columns(&runtime), 2);
    assert!(runtime.find("message").is_some(), "the conversation");
    // From the panel it is a tab.
    beside::new_tab_in_panel(&mut runtime);
    let key = Key::Text("D".to_owned());
    runtime.key(KeyEvent { key, mods: shift });
    settle(&mut runtime);
    assert_eq!(column(&runtime), (0, 2));
    assert_eq!(main_of(&runtime).surface(), Some(&Surface::Diff));
    // And with the button at the end of a row.
    let mut runtime = scene("tools");
    beside::new_tab(&mut runtime);
    click(&mut runtime, "open:d/other-place");
    assert_eq!(beside::shown(&runtime), ["diff"]);
    assert_eq!(columns(&runtime), 2);
}
